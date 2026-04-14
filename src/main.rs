mod db;
mod index;
mod mbox;
mod model;
mod search;
mod server;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "mboxq")]
struct Cli {
    #[arg(long, default_value = "mboxq.db")]
    db: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Index an mbox file into LMDB
    Index { mbox: PathBuf },
    /// CLI search
    Search {
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        after: Option<String>, // YYYY-MM-DD
        #[arg(long)]
        before: Option<String>,
        #[arg(long)]
        q: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Run the web UI
    Serve {
        #[arg(long, default_value = "127.0.0.1:8080")]
        bind: String,
        #[arg(long)]
        mbox: std::path::PathBuf,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Index { mbox } => index::run(&cli.db, &mbox),
        Cmd::Search {
            from,
            after,
            before,
            q,
            limit,
        } => search::cli(
            &cli.db,
            from.as_deref(),
            after.as_deref(),
            before.as_deref(),
            q.as_deref(),
            limit,
        ),
        Cmd::Serve { bind, mbox } => server::run(cli.db, bind, mbox),
    }
}
