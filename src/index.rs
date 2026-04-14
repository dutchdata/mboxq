use anyhow::Result;
use lmdb::{Transaction, WriteFlags};
use mail_parser::{MessageParser, MimeHeaders, PartType};
use memmap2::Mmap;
use std::collections::HashMap;
use std::fs::File;
use std::path::Path;

use crate::{
    db, mbox,
    model::{AttachmentMeta, Message},
};

fn tokenize(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 3 && t.len() <= 40)
        .map(|t| t.to_lowercase())
}

fn normalize_subject(s: &str) -> String {
    let mut t = s.trim();
    loop {
        let lower = t.to_ascii_lowercase();
        let stripped = lower
            .strip_prefix("re:")
            .or_else(|| lower.strip_prefix("fwd:"))
            .or_else(|| lower.strip_prefix("fw:"));
        match stripped {
            Some(_) => {
                let n = if lower.starts_with("fwd:") { 4 } else { 3 };
                t = t[n..].trim_start();
            }
            None => break,
        }
    }
    t.to_ascii_lowercase()
}

// union-find over String keys
struct UnionFind {
    parent: HashMap<String, String>,
}

impl UnionFind {
    fn new() -> Self {
        Self {
            parent: HashMap::new(),
        }
    }
    fn find(&mut self, x: &str) -> String {
        let p = self
            .parent
            .entry(x.to_string())
            .or_insert_with(|| x.to_string())
            .clone();
        if p == x {
            return p;
        }
        let root = self.find(&p);
        self.parent.insert(x.to_string(), root.clone());
        root
    }
    fn union(&mut self, a: &str, b: &str) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent.insert(ra, rb);
        }
    }
}

pub fn run(db_path: &Path, mbox_path: &Path) -> Result<()> {
    let db = db::open(db_path)?;
    let file = File::open(mbox_path)?;
    let mmap = unsafe { Mmap::map(&file)? };

    let parser = MessageParser::default();
    let total_bytes = mmap.len();

    // pass 1: parse all messages into memory (light fields), build union-find
    eprintln!("pass 1: parsing + building thread graph...");
    let mut uf = UnionFind::new();
    let mut msgid_to_id: HashMap<String, u64> = HashMap::new();
    let mut subject_to_key: HashMap<String, String> = HashMap::new();
    let mut msgs: Vec<Message> = Vec::new();
    let mut id: u64 = 0;

    for (offset, raw) in mbox::iter_messages(&mmap[..]) {
        let parsed = match parser.parse(raw) {
            Some(p) => p,
            None => continue,
        };

        let date = parsed.date().map(|d| d.to_timestamp()).unwrap_or(0);

        let (from_name, from_addr) = parsed
            .from()
            .and_then(|a| a.first())
            .map(|a| {
                (
                    a.name().unwrap_or("").to_string(),
                    a.address().unwrap_or("").to_lowercase(),
                )
            })
            .unwrap_or_default();

        let to: Vec<String> = parsed
            .to()
            .map(|al| {
                al.iter()
                    .filter_map(|a| a.address().map(|s| s.to_lowercase()))
                    .collect()
            })
            .unwrap_or_default();

        let subject = parsed.subject().unwrap_or("").to_string();
        let body_text = parsed
            .body_text(0)
            .map(|s| s.to_string())
            .or_else(|| parsed.body_html(0).map(|s| strip_html(&s)))
            .unwrap_or_default();

        let message_id = parsed.message_id().unwrap_or("").to_string();
        let in_reply_to = parsed.in_reply_to().as_text().unwrap_or("").to_string();
        let references: Vec<String> = parsed
            .references()
            .as_text_list()
            .map(|v| v.iter().map(|s| s.to_string()).collect())
            .unwrap_or_default();

        // attachments
        let mut attachments: Vec<AttachmentMeta> = Vec::new();
        for (i, part) in parsed.parts.iter().enumerate() {
            let is_attachment = part.attachment_name().is_some()
                || matches!(part.body, PartType::Binary(_) | PartType::InlineBinary(_));
            if !is_attachment {
                continue;
            }
            let filename = part.attachment_name().unwrap_or("(unnamed)").to_string();
            let mime_type = part
                .content_type()
                .map(|ct| {
                    let mut s = ct.ctype().to_string();
                    if let Some(st) = ct.subtype() {
                        s.push('/');
                        s.push_str(st);
                    }
                    s
                })
                .unwrap_or_else(|| "application/octet-stream".to_string());
            let size = match &part.body {
                PartType::Binary(b) | PartType::InlineBinary(b) => b.len() as u32,
                PartType::Text(t) | PartType::Html(t) => t.len() as u32,
                _ => 0,
            };
            attachments.push(AttachmentMeta {
                part_index: i as u32,
                filename,
                mime_type,
                size,
            });
        }

        let msg = Message {
            id,
            date,
            from_addr: from_addr.clone(),
            from_name,
            to,
            subject: subject.clone(),
            body_text,
            offset,
            length: raw.len() as u32,
            message_id: message_id.clone(),
            in_reply_to: in_reply_to.clone(),
            references: references.clone(),
            thread_key: String::new(), // filled in pass 2
            attachments,
        };

        // build thread graph
        if !message_id.is_empty() {
            msgid_to_id.insert(message_id.clone(), id);
            uf.find(&message_id); // ensure present
            if !in_reply_to.is_empty() {
                uf.union(&message_id, &in_reply_to);
            }
            for r in &references {
                if !r.is_empty() {
                    uf.union(&message_id, r);
                }
            }
        }

        msgs.push(msg);
        id += 1;

        if id % 5_000 == 0 {
            let pct = (offset as f64 / total_bytes as f64) * 100.0;
            eprintln!("  parsed {} msgs ({:.1}%)", id, pct);
        }
    }

    // pass 2: assign thread_key to each message, then write everything
    eprintln!("pass 2: writing to lmdb...");
    let mut txn = db.env.begin_rw_txn()?;
    let batch_size = 5_000;
    let mut in_batch = 0usize;

    for mut msg in msgs {
        // resolve thread key
        let tkey = if !msg.message_id.is_empty() {
            uf.find(&msg.message_id)
        } else {
            let norm = normalize_subject(&msg.subject);
            if norm.is_empty() {
                format!("__orphan_{}", msg.id)
            } else {
                subject_to_key
                    .entry(norm.clone())
                    .or_insert_with(|| format!("__subj_{}", norm))
                    .clone()
            }
        };
        msg.thread_key = tkey.clone();

        let key = msg.id.to_be_bytes();
        let subject = msg.subject.clone();
        let body_text = msg.body_text.clone();
        let from_addr = msg.from_addr.clone();
        let message_id = msg.message_id.clone();
        let date = msg.date;

        let val = bitcode::encode(&msg);
        txn.put(db.messages, &key, &val, WriteFlags::empty())?;
        txn.put(db.by_date, &date.to_be_bytes(), &key, WriteFlags::empty())?;
        if !from_addr.is_empty() {
            txn.put(db.by_from, &from_addr, &key, WriteFlags::empty())?;
        }
        for tok in tokenize(&subject).chain(tokenize(&body_text)) {
            let _ = txn.put(db.by_tok, &tok, &key, WriteFlags::NO_DUP_DATA);
        }
        if !message_id.is_empty() {
            txn.put(db.by_msgid, &message_id, &key, WriteFlags::empty())?;
        }
        txn.put(db.by_thread, &tkey, &key, WriteFlags::empty())?;

        in_batch += 1;
        if in_batch >= batch_size {
            txn.commit()?;
            eprintln!("  wrote {} msgs", msg.id + 1);
            txn = db.env.begin_rw_txn()?;
            in_batch = 0;
        }
    }
    txn.commit()?;
    eprintln!("done. {} messages indexed.", id);
    Ok(())
}

fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}
