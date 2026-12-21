//! Watchers accept only wake-up signals. The authoritative manifest and its
//! current permissions are fetched again by the same code used for manual sync.
use super::{Resolved, Result, Root, State, err, exists, private, read};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, time::Duration};
use tokio::{sync::mpsc, time::Instant};

#[derive(clap::Args, Debug)]
pub struct Options {
    /// Existing directory with an approved sync selection
    #[arg(long)]
    pub dir: PathBuf,
    /// Use conditional requests only, without a permanent connection
    #[arg(long)]
    pub poll_only: bool,
    /// Recheck interval, in milliseconds, even when a stream stays connected
    #[arg(long,default_value_t=30_000,value_parser=clap::value_parser!(u64).range(250..=3600000))]
    pub interval_ms: u64,
}
const POLICY: &str = "No matching automatic update policy. Run skills sync --allow-updates on the selected directory first.";

struct Worker {
    remote: Resolved,
    options: Options,
    state_path: PathBuf,
    lock: fs::File,
    plan: super::Options,
}
impl Worker {
    async fn prepare(remote: Resolved, options: Options) -> Result<Self> {
        let start = Instant::now();
        let root = loop {
            match Root::open(&options.dir, false) {
                Ok(root) => break root,
                Err(e) if e.contains("busy") && start.elapsed() < Duration::from_secs(6) => {
                    tokio::time::sleep(Duration::from_millis(70)).await
                }
                Err(e) => return Err(e),
            }
        };
        let state_path = root.state();
        let state = read::<State>(&state_path)?.ok_or(POLICY)?;
        let old = &state.owner;
        if old.workspace != remote.workspace
            || old.profile != remote.profile
            || old.device_id != remote.device_id
            || old.origin != remote.url
            || old.destination != root.dir
        {
            return Err(POLICY.into());
        }
        let policy = state.policy.ok_or(POLICY)?;
        let p = root.private.join("watch.lock");
        if exists(&p)? {
            private(&p, false)?;
        }
        let mut builder = fs::OpenOptions::new();
        builder.create(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            builder.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let lock = builder.open(&p).map_err(err)?;
        let plan = super::Options {
            dir: root.dir.clone(),
            skill: policy.skills.into_iter().collect(),
            source: policy.sources.into_iter().collect(),
            dry_run: false,
            offline: false,
            force: false,
            trust: vec![],
            allow_updates: false,
            unattended: true,
        };
        Ok(Self {
            remote,
            options,
            plan,
            state_path,
            lock,
        })
    }

    // A follower takes over once its peer exits. A short-lived bridge may do
    // its own conditional check under the ordinary sync lock when prompted.
    async fn lead(&self) -> Result<()> {
        loop {
            match self.lock.try_lock() {
                Ok(()) => return Ok(()),
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(400 + rand::random_range(0..120)))
                        .await
                }
                Err(_) => return Err("Cannot lock skill watcher".into()),
            }
        }
    }
    fn previous(&self) -> Option<State> {
        read(&self.state_path).ok().flatten()
    }
    async fn refresh(&self, trigger: &str, verbose: bool) -> Result<bool> {
        match super::run(&self.remote, self.plan.clone()).await {
            Ok(mut report) => {
                report["trigger"] = json!(trigger);
                let revoked = report["revoked"] == true;
                if verbose {
                    println!("{report}")
                } else if revoked {
                    eprintln!("Link device rejected. Check quarantined skill copies.")
                } else if report["changes"].as_array().is_some_and(|rows| {
                    rows.iter().any(|r| {
                        matches!(
                            r["action"].as_str(),
                            Some("review" | "conflict" | "modified" | "unmanaged")
                        )
                    })
                }) {
                    eprintln!("Link skills need review. Use skills sync --offline for details.")
                }
                Ok(!revoked)
            }
            Err(message) => {
                if verbose {
                    let last = self.previous().and_then(|s| s.last_verified);
                    println!(
                        "{}",
                        json!({"trigger":trigger,"offline":true,"lastVerified":last,"retry":true,"error":"Could not reconcile. Local edits are preserved."})
                    );
                }
                Err(message)
            }
        }
    }
    async fn drive(self, mut requests: mpsc::Receiver<()>, verbose: bool) -> Result<()> {
        self.lead().await?;
        let (signal, mut events) = mpsc::channel(1);
        let mut stream = Stream::default();
        let mut failures = 0u32;
        let mut stream_failures = 0u32;
        let mut connect = Instant::now();
        let mut trigger = "initial";
        loop {
            let ok = match self.refresh(trigger, verbose).await {
                Ok(false) => return Err("Device no longer authorized".into()),
                Ok(true) => {
                    failures = 0;
                    true
                }
                Err(reason) if reason.contains("policy") || reason.contains("another device") => {
                    return Err(POLICY.into());
                }
                Err(_) => {
                    failures = (failures + 1).min(7);
                    false
                }
            };
            if ok && !self.options.poll_only && stream.0.is_none() && Instant::now() >= connect {
                let r = self.remote.clone();
                let signal = signal.clone();
                stream.0 = Some(tokio::spawn(async move {
                    let _ = subscribe(&r, &signal).await;
                    let _ = signal.send(Wake::Offline).await;
                }));
            }
            let interval = if ok {
                Duration::from_millis(self.options.interval_ms)
            } else {
                retry(failures)
            };
            trigger = tokio::select! {
                _=tokio::time::sleep(interval)=>if ok{"conditional"}else{"reconnect"},
                incoming=requests.recv()=>if incoming.is_some(){"hint"}else{return Ok(())},
                Some(event)=events.recv()=>match event {
                    Wake::Connect=>{stream_failures=0;"subscribed"},
                    Wake::Changed=>"event",
                    Wake::Offline=>{
                        stream.0.take();
                        stream_failures=(stream_failures+1).min(7);
                        connect=Instant::now()+retry(stream_failures);
                        "reconcile"
                    },
                },
            };
            if matches!(trigger, "event" | "hint" | "subscribed") {
                tokio::time::sleep(Duration::from_millis(105)).await;
                while requests.try_recv().is_ok() {}
            }
        }
    }
}
fn retry(failures: u32) -> Duration {
    Duration::from_millis((250u64 << failures.min(7)) + rand::random_range(0..190))
}

#[derive(Default)]
struct Stream(Option<tokio::task::JoinHandle<()>>);
impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort()
        }
    }
}
enum Wake {
    Connect,
    Changed,
    Offline,
}

async fn subscribe(r: &Resolved, tx: &mpsc::Sender<Wake>) -> Result<()> {
    use crate::mcp::modern;
    let id = crate::ids::new_call_id();
    let req = json!({"jsonrpc":"2.0","id":id,"method":"subscriptions/listen","params":{"_meta":modern::meta(),"notifications":{"resourcesListChanged":true}}});
    let mut response = r
        .client
        .post(format!("{}/mcp/{}", r.url, r.profile))
        .header("accept", "application/json, text/event-stream")
        .headers(modern::headers(&req)?)
        .json(&req)
        .timeout(Duration::from_secs(3600))
        .send()
        .await
        .map_err(|_| "Stream unavailable")?;
    if !response.status().is_success()
        || !response
            .headers()
            .get("content-type")
            .is_some_and(|h| h.to_str().is_ok_and(|v| v.starts_with("text/event-stream")))
    {
        return Err("No event stream".into());
    }
    let mut ack = false;
    let mut buf = Vec::new();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(16), response.chunk())
        .await
        .map_err(|_| "Watch timed out")?
        .map_err(|_| "Connection closed")?
    {
        for b in chunk {
            if b != b'\n' {
                if buf.len() > 65536 {
                    return Err("Notification too large".into());
                }
                buf.push(b);
                continue;
            }
            if let Some(data) = buf.strip_prefix(b"data:") {
                let packet: Value = serde_json::from_slice(data).map_err(|_| "Invalid event")?;
                if packet["params"]["_meta"]["io.modelcontextprotocol/subscriptionId"] != id {
                    return Err("End of subscription".into());
                }
                if !ack {
                    if packet["method"] != "notifications/subscriptions/acknowledged"
                        || packet["params"]["notifications"]["resourcesListChanged"] != true
                    {
                        return Err("Unsupported subscription".into());
                    }
                    ack = true;
                    tx.send(Wake::Connect).await.map_err(|_| "Watcher closed")?;
                } else if packet["method"] == "notifications/resources/list_changed" {
                    let _ = tx.try_send(Wake::Changed);
                }
            }
            buf.clear()
        }
    }
    Ok(())
}

pub async fn run(remote: Resolved, options: Options) -> Result<()> {
    let worker = Worker::prepare(remote, options).await?;
    let (_tx, rx) = mpsc::channel(1);
    tokio::select! {
        result=worker.drive(rx,true)=>result,
        _=tokio::signal::ctrl_c()=>Ok(())
    }
}

pub(crate) struct Bridge {
    state: PathBuf,
    wake: mpsc::Sender<()>,
    _lifetime: Stream,
    on_request: Option<Worker>,
}
impl Bridge {
    pub async fn open(c: &crate::config::Config) -> Result<Option<Self>> {
        let Some((dir, on_request)) = &c.skill_sync else {
            return Ok(None);
        };
        let worker = Worker::prepare(
            c.remote.clone().ok_or(POLICY)?,
            Options {
                dir: dir.clone(),
                poll_only: false,
                interval_ms: 30000,
            },
        )
        .await?;
        let state = worker.state_path.clone();
        let (wake, rx) = mpsc::channel(1);
        let (on_request, task) = if *on_request {
            (Some(worker), None)
        } else {
            (
                None,
                Some(tokio::spawn(async move {
                    if worker.drive(rx, false).await.is_err() {
                        eprintln!(
                            "Link skill watcher stopped. Check the saved device and update policy."
                        )
                    }
                })),
            )
        };
        Ok(Some(Self {
            state,
            wake,
            on_request,
            _lifetime: Stream(task),
        }))
    }
    pub fn request(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let digest = read::<State>(&self.state)
            .ok()
            .flatten()
            .and_then(|s| s.catalog.map(|c| c.digest))
            .unwrap_or_else(|| "unknown".into());
        req.header("x-link-skills-revision", digest)
    }
    pub async fn response(&self, res: &reqwest::Response) {
        if res.status() == reqwest::StatusCode::UNAUTHORIZED
            || res
                .headers()
                .get("x-link-skills-status")
                .is_some_and(|h| h == "stale")
            || (self.on_request.is_some() && !res.headers().contains_key("x-link-skills-status"))
        {
            if let Some(worker) = &self.on_request {
                // One-shot clients may close stdin immediately after the result.
                // Finish the conditional check before returning the original RPC.
                if worker.refresh("hint", false).await.is_err() {
                    eprintln!(
                        "Link could not reconcile local skills. Retry sync or check offline status."
                    );
                }
            } else {
                let _ = self.wake.try_send(());
            }
        }
    }
}
