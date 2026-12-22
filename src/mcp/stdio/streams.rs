//! A single writer multiplexes newline-delimited results and bounded, cancellable
//! listeners. A generation number prevents packets leaking into a reused RPC ID.
use crate::{
    engine::LinkEngine,
    mcp::{
        modern,
        subscriptions::{Listener, LocalLegacy},
    },
};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncWriteExt, Lines, Stdout},
    sync::mpsc,
    task::JoinHandle,
};

const LEGACY: &str = "legacy";
const META: &str = "io.modelcontextprotocol/subscriptionId";
type Result<T> = std::result::Result<T, String>;
struct Item {
    key: String,
    generation: u64,
    value: Option<Value>,
}
struct Sender {
    out: mpsc::Sender<Item>,
    key: String,
    generation: u64,
}
impl Sender {
    async fn send(&self, v: Option<Value>) -> Result<()> {
        self.out
            .send(Item {
                key: self.key.clone(),
                generation: self.generation,
                value: v,
            })
            .await
            .map_err(|_| "Stdio output closed".into())
    }
}
pub(super) struct Streams {
    active: HashMap<String, (u64, JoinHandle<()>)>,
    generation: u64,
    tx: mpsc::Sender<Item>,
    rx: mpsc::Receiver<Item>,
    local: Option<LocalLegacy>,
    advertised: bool,
}
impl Drop for Streams {
    fn drop(&mut self) {
        for (_, handle) in self.active.values() {
            handle.abort()
        }
    }
}
impl Streams {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel(24);
        Self {
            active: HashMap::new(),
            generation: 0,
            tx,
            rx,
            local: None,
            advertised: false,
        }
    }
    pub fn negotiated(&mut self, capabilities: &Value) {
        self.advertised = capabilities["tools"]["listChanged"] == true
            || capabilities["resources"]["listChanged"] == true
            || capabilities["resources"]["subscribe"] == true
            || capabilities["prompts"]["listChanged"] == true;
    }
    fn cancel(&mut self, key: &str) {
        if let Some((_, job)) = self.active.remove(key) {
            job.abort()
        }
    }
    fn allocate(&mut self, id: &str) -> Result<Sender> {
        if self.active.len() >= 16 || self.active.contains_key(id) {
            return Err("Duplicate or excessive subscriptions".into());
        }
        self.generation = self.generation.wrapping_add(1);
        Ok(Sender {
            out: self.tx.clone(),
            key: id.into(),
            generation: self.generation,
        })
    }
    fn keep(&mut self, id: String, handle: JoinHandle<()>) {
        self.active.insert(id, (self.generation, handle));
    }
    pub async fn next<R: AsyncBufRead + Unpin>(
        &mut self,
        lines: &mut Lines<R>,
        stdout: &mut Stdout,
    ) -> Result<Option<String>> {
        loop {
            tokio::select! {
                line=lines.next_line()=>return line.map_err(|e|e.to_string()),
                Some(item)=self.rx.recv()=>{
                    if !self.active.get(&item.key).is_some_and(|(v,_)|*v==item.generation){continue}
                    if let Some(value)=item.value{
                        write(stdout,&value).await?;
                    } else {
                        self.active.remove(&item.key);
                        if item.key == LEGACY {
                            self.local = None;
                        }
                    }
                }
            }
        }
    }
    fn control(&mut self, p: &Value) -> bool {
        if p["method"] == "initialize" {
            self.cancel(LEGACY);
            self.advertised = false;
            self.local = None;
        }
        if p["method"] == "notifications/cancelled" {
            let key = p["params"]["requestId"].to_string();
            if self.active.contains_key(&key) {
                self.cancel(&key);
                return true;
            }
        }
        false
    }
    fn pump(&mut self, key: String, tx: Sender, mut stream: Listener) {
        self.keep(
            key,
            tokio::spawn(async move {
                while let Some(packet) = stream.next().await {
                    if !packet.is_null() && tx.send(Some(packet)).await.is_err() {
                        return;
                    }
                }
                let _ = tx.send(None).await;
            }),
        )
    }
    async fn local(&mut self, e: &LinkEngine, p: &Value, stdout: &mut Stdout) -> Result<bool> {
        if self.control(p) {
            return Ok(true);
        }
        if p["method"] == "subscriptions/listen" {
            let key = p["id"].to_string();
            let tx = self.allocate(&key)?;
            let listener = Listener::modern(e.clone(), p).await?;
            self.pump(key, tx, listener);
            return Ok(true);
        }
        if matches!(
            p["method"].as_str(),
            Some("resources/subscribe" | "resources/unsubscribe" | "notifications/initialized")
        ) && !modern::selected(p)
        {
            if self.local.is_none() {
                let tx = self.allocate(LEGACY)?;
                let (session, listener) = LocalLegacy::open(e).await?;
                self.local = Some(session);
                self.pump(LEGACY.into(), tx, listener);
            }
            if p["method"] != "notifications/initialized" {
                let result = self.local.as_ref().unwrap().update(e, p).await;
                write(stdout, &result).await?;
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub async fn standalone(
        &mut self,
        e: &LinkEngine,
        p: &Value,
        stdout: &mut Stdout,
    ) -> Result<bool> {
        match self.local(e, p, stdout).await {
            Ok(v) => Ok(v),
            Err(msg) => {
                write(stdout, &failure(&p["id"], &msg)).await?;
                Ok(true)
            }
        }
    }
    pub async fn proxy(
        &mut self,
        client: &reqwest::Client,
        url: &str,
        h: &reqwest::header::HeaderMap,
        p: &Value,
        stdout: &mut Stdout,
    ) -> Result<bool> {
        if self.control(p) {
            return Ok(true);
        }
        let is_modern = p["method"] == "subscriptions/listen";
        if !is_modern
            && (!self.advertised
                || self.active.contains_key(LEGACY)
                || modern::selected(p)
                || !h.contains_key("mcp-session-id")
                || !matches!(
                    p["method"].as_str(),
                    Some("resources/subscribe" | "notifications/initialized")
                ))
        {
            return Ok(false);
        }
        let id = p["id"].clone();
        let key = if is_modern {
            id.to_string()
        } else {
            LEGACY.into()
        };
        let tx = match self.allocate(&key) {
            Ok(tx) => tx,
            Err(msg) => {
                write(stdout, &failure(&id, &msg)).await?;
                return Ok(true);
            }
        };
        let req = if is_modern {
            if modern::validate(p).is_err() || !(id.is_i64() || id.is_string()) {
                write(stdout, &failure(&id, "Invalid subscription metadata or ID")).await?;
                return Ok(true);
            }
            client.post(url).headers(modern::headers(p)?).json(p)
        } else {
            client.get(url).headers(h.clone())
        };
        let req = req
            .header("Accept", "application/json, text/event-stream")
            .timeout(Duration::from_secs(86400));
        let (ready, opened) = tokio::sync::oneshot::channel();
        self.keep(
            key,
            tokio::spawn(async move {
                let result = relay(req, &tx, is_modern.then_some(&id), ready).await;
                if result.is_err() && is_modern {
                    let _ = tx
                        .send(Some(failure(
                            &id,
                            "Subscription ended. Resubscribe and reconcile the catalog.",
                        )))
                        .await;
                }
                let _ = tx.send(None).await;
            }),
        );
        if !is_modern {
            let _ = tokio::time::timeout(Duration::from_secs(3), opened).await;
        }
        Ok(is_modern)
    }
}

fn failure(id: &Value, msg: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":msg}})
}
pub(super) async fn write(out: &mut Stdout, v: &Value) -> Result<()> {
    out.write_all(format!("{v}\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    out.flush().await.map_err(|e| e.to_string())
}
async fn relay(
    request: reqwest::RequestBuilder,
    tx: &Sender,
    id: Option<&Value>,
    ready: tokio::sync::oneshot::Sender<()>,
) -> Result<()> {
    let mut res = request.send().await.map_err(|_| "Unavailable")?;
    if !res.status().is_success()
        || !res
            .headers()
            .get("content-type")
            .is_some_and(|v| v.to_str().is_ok_and(|v| v.starts_with("text/event-stream")))
    {
        return Err("Invalid event stream".into());
    }
    let _ = ready.send(());
    let mut buffer = Vec::new();
    let mut data = Vec::new();
    let mut first = true;
    while let Some(chunk) = res.chunk().await.map_err(|_| "Interrupted")? {
        for b in chunk {
            if buffer.len() + data.len() > 1024 * 1024 {
                return Err("Event too large".into());
            }
            if b != b'\n' {
                buffer.push(b);
                continue;
            }
            if buffer.last() == Some(&b'\r') {
                buffer.pop();
            }
            if let Some(field) = buffer.strip_prefix(b"data:") {
                data.extend_from_slice(field);
                data.push(b'\n');
            } else if buffer.is_empty() && !data.is_empty() {
                let v: Value = serde_json::from_slice(&data).map_err(|_| "Invalid event")?;
                data.clear();
                if let Some(id) = id {
                    if v["id"] == *id && v["result"]["_meta"][META] == *id {
                        tx.send(Some(v)).await?;
                        return Ok(());
                    }
                    if v["params"]["_meta"][META] != *id
                        || first && v["method"] != "notifications/subscriptions/acknowledged"
                    {
                        return Err("Mismatched subscription".into());
                    }
                }
                if !matches!(
                    v["method"].as_str(),
                    Some(
                        "notifications/subscriptions/acknowledged"
                            | "notifications/resources/updated"
                            | "notifications/resources/list_changed"
                            | "notifications/tools/list_changed"
                            | "notifications/prompts/list_changed"
                    )
                ) {
                    return Err("Unexpected event".into());
                }
                first = false;
                tx.send(Some(v)).await?;
            }
            buffer.clear();
        }
    }
    if id.is_some() {
        return Err("No completion".into());
    }
    Ok(())
}
