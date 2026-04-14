use anyhow::Result;
use chrono::NaiveDate;
use lmdb::{Cursor, Transaction};
use std::collections::HashSet;
use std::path::Path;

use crate::{db, model::Message};

fn parse_day_start(s: &str) -> Result<i64> {
    let d = NaiveDate::parse_from_str(s, "%Y-%m-%d")?;
    Ok(d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp())
}

fn parse_day_end(s: &str) -> Result<i64> {
    let d = NaiveDate::parse_from_str(s, "%Y-%m-%d")?;
    Ok(d.and_hms_opt(23, 59, 59).unwrap().and_utc().timestamp())
}

fn to_u64(v: &[u8]) -> Result<u64> {
    let arr: [u8; 8] = v.try_into().map_err(anyhow::Error::msg)?;
    Ok(u64::from_be_bytes(arr))
}

fn to_i64(v: &[u8]) -> Result<i64> {
    let arr: [u8; 8] = v.try_into().map_err(anyhow::Error::msg)?;
    Ok(i64::from_be_bytes(arr))
}

pub fn query(
    db: &db::Db,
    from: Option<&str>,
    after: Option<&str>,
    before: Option<&str>,
    q: Option<&str>,
) -> Result<Vec<Message>> {
    let txn = db.env.begin_ro_txn()?;
    let mut candidates: Option<HashSet<u64>> = None;

    // sender substring (scans all; for exact match use iter_dup_of)
    if let Some(addr) = from {
        let needle = addr.to_lowercase();
        let mut set: HashSet<u64> = HashSet::new();
        let mut cur = txn.open_ro_cursor(db.by_from)?;
        for (k, v) in cur.iter() {
            let key = std::str::from_utf8(k).unwrap_or("");
            if key.contains(&needle) {
                set.insert(to_u64(v)?);
            }
        }
        candidates = Some(intersect(candidates, set));
    }

    // date range
    if after.is_some() || before.is_some() {
        let lo_ts = after.map(parse_day_start).transpose()?.unwrap_or(0);
        let hi_ts = before.map(parse_day_end).transpose()?.unwrap_or(i64::MAX);
        let lo_bytes = lo_ts.to_be_bytes();

        let mut set: HashSet<u64> = HashSet::new();
        let mut cur = txn.open_ro_cursor(db.by_date)?;
        for (k, v) in cur.iter_from(&lo_bytes) {
            let ts = to_i64(k)?;
            if ts > hi_ts {
                break;
            }
            set.insert(to_u64(v)?);
        }
        candidates = Some(intersect(candidates, set));
    }

    // full-text tokens (AND across tokens)
    if let Some(qstr) = q {
        for tok in qstr.split_whitespace().map(|s| s.to_lowercase()) {
            let mut set: HashSet<u64> = HashSet::new();
            let mut cur = txn.open_ro_cursor(db.by_tok)?;
            for (k, v) in cur.iter_from(&tok) {
                if k != tok.as_bytes() {
                    break;
                }
                set.insert(to_u64(v)?);
            }
            candidates = Some(intersect(candidates, set));
        }
    }

    // materialize
    let ids = candidates.unwrap_or_default();
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let key = id.to_be_bytes();
        if let Ok(bytes) = txn.get(db.messages, &key) {
            let msg: Message = bitcode::decode(bytes)?;
            out.push(msg);
        }
    }
    out.sort_by_key(|m| std::cmp::Reverse(m.date));
    Ok(out)
}

fn intersect(a: Option<HashSet<u64>>, b: HashSet<u64>) -> HashSet<u64> {
    match a {
        None => b,
        Some(a) => a.intersection(&b).copied().collect(),
    }
}

pub fn cli(
    db_path: &Path,
    from: Option<&str>,
    after: Option<&str>,
    before: Option<&str>,
    q: Option<&str>,
    limit: usize,
) -> Result<()> {
    let db = db::open(db_path)?;
    let results = query(&db, from, after, before, q)?;
    for m in results.into_iter().take(limit) {
        let ts = chrono::DateTime::<chrono::Utc>::from_timestamp(m.date, 0)
            .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "????".into());
        println!("[{}] {} | {} | {}", m.id, ts, m.from_addr, m.subject);
    }
    Ok(())
}
