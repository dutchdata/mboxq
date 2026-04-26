# mboxq

instant search for mbox files. local, fast, single binary.

`mbox` + `query`

![main screen](screenshots/main_screen.webp)

## what it does

- index any mbox file (e.g. gmail takeout) into lmdb
- search by sender, date range, full-text — or any combo
- threaded view (in-reply-to / references / subject fallback)
- view raw, parsed text, html, headers, or attachments
- download attachments
- export individual messages as `.eml` (handy for legal / archival)

## requirements

- rust (edition 2024, so stable >= 1.85)
- an mbox file (gmail: takeout → mail → `All mail Including Spam and Trash.mbox`)

## setup

```sh
cargo build --release
```

### index your mbox

```sh
./target/release/mboxq --db ./mboxq.db index /path/to/mail.mbox
```

### serve the web ui

```sh
./target/release/mboxq --db ./mboxq.db serve --mbox /path/to/mail.mbox
```

open http://127.0.0.1:8080

### or search from the cli

```sh
./target/release/mboxq --db ./mboxq.db search --q "invoice" --after 2024-01-01
```

search flags: `--from`, `--after`, `--before`, `--q`, `--limit`

## config

| flag | scope | default | note |
|---|---|---|---|
| `--db` | global | `mboxq.db` | lmdb directory |
| `--bind` | serve | `127.0.0.1:8080` | serve address |
| `--mbox` | serve | (required) | path to mbox file |

## reset

delete the `--db` directory to force reindex.