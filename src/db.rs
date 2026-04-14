use anyhow::Result;
use lmdb::{Database, DatabaseFlags, Environment, EnvironmentFlags};
use std::path::Path;

pub struct Db {
    pub env: Environment,
    pub messages: Database,
    pub by_date: Database,
    pub by_from: Database,
    pub by_tok: Database,
    pub by_msgid: Database,
    pub by_thread: Database,
}

pub fn open(path: &Path) -> Result<Db> {
    std::fs::create_dir_all(path)?;
    let env = Environment::new()
        .set_max_dbs(16)
        .set_map_size(16 * 1024 * 1024 * 1024) // 16 GiB
        .set_flags(EnvironmentFlags::WRITE_MAP)
        .open(path)?;

    let messages = env.create_db(Some("messages"), DatabaseFlags::empty())?;
    let dup = DatabaseFlags::DUP_SORT | DatabaseFlags::DUP_FIXED;
    let by_date = env.create_db(Some("by_date"), dup)?;
    let by_from = env.create_db(Some("by_from"), dup)?;
    let by_tok = env.create_db(Some("by_tok"), dup)?;
    let by_msgid = env.create_db(Some("by_msgid"), DatabaseFlags::empty())?;
    let by_thread = env.create_db(Some("by_thread"), dup)?;
    Ok(Db {
        env,
        messages,
        by_date,
        by_from,
        by_tok,
        by_msgid,
        by_thread,
    })
}
