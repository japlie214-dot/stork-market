//! The little of Telegram's Bot API the bot uses (telegram.go).

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::Context as _;
use rb_net::{Http, Request};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

#[derive(Clone)]
pub(crate) struct Api {
    /// https://api.telegram.org/bot<token>
    pub base: String,
    pub http: Http,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Update {
    #[serde(rename = "update_id")]
    pub id: i64,
    pub message: Option<Message>,
    #[serde(rename = "callback_query")]
    pub callback: Option<Callback>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Callback {
    pub id: String,
    pub from: User,
    pub data: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Message {
    #[serde(rename = "message_id")]
    pub id: i64,
    pub chat: User,
    pub from: User,
    pub text: String,
}

/// A user, or a chat (its id only).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct User {
    pub id: i64,
    pub username: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Button {
    pub text: String,
    #[serde(rename = "callback_data")]
    pub data: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Keyboard {
    #[serde(rename = "inline_keyboard")]
    pub rows: Vec<Vec<Button>>,
}

/// One picture of an album.
pub(crate) struct Photo {
    pub path: PathBuf,
    pub caption: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Answer {
    ok: bool,
    description: String,
    result: Value,
}

impl Api {
    // PORT-GAP: Go drops the idle connections after a timeout, for a proxy
    // that drops tunnels without closing them; rb_net has no way to.
    async fn send<T: DeserializeOwned>(&self, method: &str, content_type: &str, body: Vec<u8>) -> anyhow::Result<T> {
        let req = Request::post(format!("{}/{method}", self.base), body).header("Content-Type", content_type);
        // The token stays out of errors: they may carry the address.
        let resp = self
            .http
            .send(req)
            .await
            .map_err(|e| anyhow::anyhow!("telegram {method}: {}", e.to_string().replace(&self.base, "telegram")))?;
        let r: Answer = serde_json::from_slice(&resp.body).with_context(|| format!("telegram {method}: HTTP {}", resp.status))?;
        anyhow::ensure!(r.ok, "telegram {method}: {}", r.description);
        serde_json::from_value(r.result).with_context(|| format!("telegram {method}"))
    }

    /// Posts `params` as JSON.
    async fn call<T: DeserializeOwned>(&self, method: &str, params: Value) -> anyhow::Result<T> {
        self.send(method, "application/json", serde_json::to_vec(&params)?).await
    }

    /// Uploads the picture at `path` with a caption and buttons.
    pub async fn send_photo(&self, chat: i64, path: &Path, caption: &str, kb: Option<&Keyboard>) -> anyhow::Result<Message> {
        let mut fields = vec![("chat_id", chat.to_string()), ("caption", caption.to_owned())];
        if let Some(kb) = kb {
            fields.push(("reply_markup", serde_json::to_string(kb)?));
        }
        self.upload("sendPhoto", &fields, &[("photo".into(), path)]).await
    }

    /// Sends up to 10 pictures as one message.
    pub async fn send_album(&self, chat: i64, ps: &[Photo]) -> anyhow::Result<()> {
        let mut media = Vec::new();
        let mut files = Vec::new();
        for (i, p) in ps.iter().enumerate() {
            let name = format!("p{i}");
            let mut m = json!({"type": "photo", "media": format!("attach://{name}")});
            if !p.caption.is_empty() {
                m["caption"] = p.caption.clone().into();
            }
            media.push(m);
            files.push((name, p.path.as_path()));
        }
        let fields = [("chat_id", chat.to_string()), ("media", serde_json::to_string(&media)?)];
        self.upload::<Value>("sendMediaGroup", &fields, &files).await.map(drop)
    }

    // Posts the fields and the files at their paths, by field name.
    async fn upload<T: DeserializeOwned>(&self, method: &str, fields: &[(&str, String)], files: &[(String, &Path)]) -> anyhow::Result<T> {
        static N: AtomicU64 = AtomicU64::new(0);
        let boundary = format!(
            "rustbar-{:x}-{:x}",
            chrono::Utc::now().timestamp_micros(),
            N.fetch_add(1, Ordering::Relaxed)
        );
        let mut body = Vec::new();
        for (k, v) in fields {
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").into_bytes());
        }
        for (name, path) in files {
            let data = std::fs::read(path)?;
            let file = path.file_name().unwrap_or_default().to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
            body.extend(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\n\
                     Content-Type: application/octet-stream\r\n\r\n"
                )
                .into_bytes(),
            );
            body.extend(data);
            body.extend(b"\r\n");
        }
        body.extend(format!("--{boundary}--\r\n").into_bytes());
        self.send(method, &format!("multipart/form-data; boundary={boundary}"), body).await
    }

    pub async fn send_text(&self, chat: i64, text: &str) -> anyhow::Result<()> {
        self.call::<Value>("sendMessage", json!({"chat_id": chat, "text": text})).await.map(drop)
    }

    /// Sends `text` as an answer to message `to`, quoting it.
    pub async fn reply(&self, chat: i64, to: i64, text: &str) -> anyhow::Result<()> {
        let p = json!({"chat_id": chat, "text": text,
            "reply_parameters": {"message_id": to, "allow_sending_without_reply": true}});
        self.call::<Value>("sendMessage", p).await.map(drop)
    }

    /// Replaces a photo's caption and buttons; `kb` `None` takes them away.
    pub async fn edit_caption(&self, chat: i64, msg: i64, caption: &str, kb: Option<Keyboard>) -> anyhow::Result<()> {
        let p = json!({"chat_id": chat, "message_id": msg, "caption": caption, "reply_markup": kb.unwrap_or_default()});
        self.call::<Value>("editMessageCaption", p).await.map(drop)
    }

    pub async fn answer(&self, id: &str, text: &str) -> anyhow::Result<()> {
        self.call::<Value>("answerCallbackQuery", json!({"callback_query_id": id, "text": text})).await.map(drop)
    }

    pub async fn updates(&self, offset: i64, wait: u32) -> anyhow::Result<Vec<Update>> {
        let p = json!({"offset": offset, "timeout": wait, "allowed_updates": ["message", "callback_query"]});
        self.call("getUpdates", p).await
    }
}
