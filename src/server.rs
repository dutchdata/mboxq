use actix_files::NamedFile;
use actix_web::{App, HttpResponse, HttpServer, Responder, get, web};
use mail_parser::{MessageParser, MimeHeaders, PartType};
use memmap2::Mmap;
use serde::Deserialize;
use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;

use crate::{db, search};

struct AppState {
    db: db::Db,
    mmap: Mmap,
}

#[derive(Deserialize)]
struct Query {
    from: Option<String>,
    after: Option<String>,
    before: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
}

#[get("/api/search")]
async fn api_search(state: web::Data<Arc<AppState>>, q: web::Query<Query>) -> impl Responder {
    let res = search::query(
        &state.db,
        q.from.as_deref(),
        q.after.as_deref(),
        q.before.as_deref(),
        q.q.as_deref(),
    );
    match res {
        Ok(mut v) => {
            v.truncate(q.limit.unwrap_or(500));
            HttpResponse::Ok().json(v)
        }
        Err(e) => HttpResponse::InternalServerError().body(e.to_string()),
    }
}

#[get("/api/message/{id}")]
async fn api_message(state: web::Data<Arc<AppState>>, path: web::Path<u64>) -> impl Responder {
    use lmdb::Transaction;
    let id = path.into_inner();
    let txn = match state.db.env.begin_ro_txn() {
        Ok(t) => t,
        Err(e) => return HttpResponse::InternalServerError().body(e.to_string()),
    };
    match txn.get(state.db.messages, &id.to_be_bytes()) {
        Ok(bytes) => match bitcode::decode::<crate::model::Message>(bytes) {
            Ok(m) => HttpResponse::Ok().json(m),
            Err(e) => HttpResponse::InternalServerError().body(e.to_string()),
        },
        Err(_) => HttpResponse::NotFound().finish(),
    }
}

fn raw_bytes<'a>(state: &'a AppState, id: u64) -> Option<&'a [u8]> {
    use lmdb::Transaction;
    let txn = state.db.env.begin_ro_txn().ok()?;
    let bytes = txn.get(state.db.messages, &id.to_be_bytes()).ok()?;
    let msg: crate::model::Message = bitcode::decode(bytes).ok()?;
    let start = msg.offset as usize;
    let end = start + msg.length as usize;
    state.mmap.get(start..end)
}

fn load_msg(state: &AppState, id: u64) -> Option<crate::model::Message> {
    use lmdb::Transaction;
    let txn = state.db.env.begin_ro_txn().ok()?;
    let bytes = txn.get(state.db.messages, &id.to_be_bytes()).ok()?;
    bitcode::decode(bytes).ok()
}

#[get("/api/message/{id}/raw")]
async fn api_message_raw(state: web::Data<Arc<AppState>>, path: web::Path<u64>) -> impl Responder {
    match raw_bytes(&state, path.into_inner()) {
        Some(bytes) => HttpResponse::Ok()
            .content_type("text/plain; charset=utf-8")
            .body(String::from_utf8_lossy(bytes).into_owned()),
        None => HttpResponse::NotFound().finish(),
    }
}

#[get("/api/message/{id}/full")]
async fn api_message_full(state: web::Data<Arc<AppState>>, path: web::Path<u64>) -> impl Responder {
    let bytes = match raw_bytes(&state, path.into_inner()) {
        Some(b) => b,
        None => return HttpResponse::NotFound().finish(),
    };
    let parsed = match MessageParser::default().parse(bytes) {
        Some(p) => p,
        None => return HttpResponse::InternalServerError().body("parse failed"),
    };

    let headers: Vec<[String; 2]> = parsed
        .headers()
        .iter()
        .map(|h| {
            [
                h.name().to_string(),
                h.value().as_text().unwrap_or("").to_string(),
            ]
        })
        .collect();

    let text = parsed
        .body_text(0)
        .map(|s| s.to_string())
        .unwrap_or_default();
    let html = parsed
        .body_html(0)
        .map(|s| s.to_string())
        .unwrap_or_default();
    let attachments: Vec<String> = parsed
        .attachments()
        .map(|a| a.attachment_name().unwrap_or("(unnamed)").to_string())
        .collect();

    HttpResponse::Ok().json(serde_json::json!({
        "headers": headers,
        "text": text,
        "html": html,
        "attachments": attachments,
    }))
}

#[get("/api/message/{id}/eml")]
async fn api_message_eml(state: web::Data<Arc<AppState>>, path: web::Path<u64>) -> impl Responder {
    let id = path.into_inner();
    match raw_bytes(&state, id) {
        Some(bytes) => {
            let clean: &[u8] = if bytes.starts_with(b"From ") {
                match bytes.iter().position(|&b| b == b'\n') {
                    Some(i) => &bytes[i + 1..],
                    None => bytes,
                }
            } else {
                bytes
            };
            HttpResponse::Ok()
                .content_type("message/rfc822")
                .insert_header((
                    "Content-Disposition",
                    format!("attachment; filename=\"msg-{}.eml\"", id),
                ))
                .body(clean.to_vec())
        }
        None => HttpResponse::NotFound().finish(),
    }
}

#[get("/api/message/{id}/thread")]
async fn api_thread(state: web::Data<Arc<AppState>>, path: web::Path<u64>) -> impl Responder {
    use lmdb::{Cursor, Transaction};
    let id = path.into_inner();
    let msg = match load_msg(&state, id) {
        Some(m) => m,
        None => return HttpResponse::NotFound().finish(),
    };
    let tkey = msg.thread_key.clone();
    if tkey.is_empty() {
        return HttpResponse::Ok().json(Vec::<serde_json::Value>::new());
    }

    let txn = match state.db.env.begin_ro_txn() {
        Ok(t) => t,
        Err(e) => return HttpResponse::InternalServerError().body(e.to_string()),
    };
    let mut cur = match txn.open_ro_cursor(state.db.by_thread) {
        Ok(c) => c,
        Err(e) => return HttpResponse::InternalServerError().body(e.to_string()),
    };

    let mut ids: Vec<u64> = Vec::new();
    for (k, v) in cur.iter_from(&tkey) {
        if k != tkey.as_bytes() {
            break;
        }
        let arr: [u8; 8] = match v.try_into() {
            Ok(a) => a,
            Err(_) => continue,
        };
        ids.push(u64::from_be_bytes(arr));
    }
    drop(cur);

    let mut msgs: Vec<crate::model::Message> = Vec::with_capacity(ids.len());
    for mid in ids {
        if let Ok(bytes) = txn.get(state.db.messages, &mid.to_be_bytes()) {
            if let Ok(m) = bitcode::decode::<crate::model::Message>(bytes) {
                msgs.push(m);
            }
        }
    }
    msgs.sort_by_key(|m| m.date);
    HttpResponse::Ok().json(msgs)
}

#[get("/api/message/{id}/attachment/{part}")]
async fn api_attachment(
    state: web::Data<Arc<AppState>>,
    path: web::Path<(u64, u32)>,
) -> impl Responder {
    let (id, part_idx) = path.into_inner();
    let bytes = match raw_bytes(&state, id) {
        Some(b) => b,
        None => return HttpResponse::NotFound().finish(),
    };
    let parsed = match MessageParser::default().parse(bytes) {
        Some(p) => p,
        None => return HttpResponse::InternalServerError().body("parse failed"),
    };

    let part = match parsed.parts.get(part_idx as usize) {
        Some(p) => p,
        None => return HttpResponse::NotFound().finish(),
    };

    let filename = part.attachment_name().unwrap_or("attachment").to_string();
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

    let data: Vec<u8> = match &part.body {
        PartType::Binary(b) | PartType::InlineBinary(b) => b.to_vec(),
        PartType::Text(t) | PartType::Html(t) => t.as_bytes().to_vec(),
        _ => return HttpResponse::NotFound().finish(),
    };

    HttpResponse::Ok()
        .content_type(mime_type)
        .insert_header((
            "Content-Disposition",
            format!("attachment; filename=\"{}\"", filename.replace('"', "_")),
        ))
        .body(data)
}

#[get("/")]
async fn index() -> impl Responder {
    NamedFile::open_async("static/index.html").await
}

#[actix_web::main]
pub async fn run(db_path: PathBuf, bind: String, mbox_path: PathBuf) -> anyhow::Result<()> {
    let file = File::open(&mbox_path)?;
    let mmap = unsafe { Mmap::map(&file)? };
    let state = Arc::new(AppState {
        db: db::open(&db_path)?,
        mmap,
    });
    let data = web::Data::new(state);
    HttpServer::new(move || {
        App::new()
            .app_data(data.clone())
            .service(api_search)
            .service(api_message)
            .service(api_message_raw)
            .service(api_message_full)
            .service(api_message_eml)
            .service(api_thread)
            .service(api_attachment)
            .service(index)
    })
    .bind(&bind)?
    .run()
    .await?;
    Ok(())
}
