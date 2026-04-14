use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Encode, Decode)]
pub struct Message {
    pub id: u64,
    pub date: i64,
    pub from_addr: String,
    pub from_name: String,
    pub to: Vec<String>,
    pub subject: String,
    pub body_text: String,
    pub offset: u64,
    pub length: u32,
    pub message_id: String,
    pub in_reply_to: String,
    pub references: Vec<String>,
    pub thread_key: String,
    pub attachments: Vec<AttachmentMeta>,
}

#[derive(Serialize, Deserialize, Clone, Encode, Decode)]
pub struct AttachmentMeta {
    pub part_index: u32,
    pub filename: String,
    pub mime_type: String,
    pub size: u32,
}
