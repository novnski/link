//! The native desktop uses the paired CLI as a narrow stdio client. Credentials
//! remain in the local vault. The desktop never sees a network bearer.
use super::{Config, Value, json, remotes, skills::response};
use std::io::Read;

pub(super) async fn start(
    config: &Config,
    name: Option<&str>,
    request: bool,
) -> Result<(), String> {
    let remote = if name.is_some() {
        remotes::resolve(config, name)?
    } else {
        None
    };
    if request {
        let mut raw = vec![];
        std::io::stdin()
            .take(65537)
            .read_to_end(&mut raw)
            .map_err(|_| "Invalid desktop request")?;
        if raw.len() > 65536 {
            return Err("Oversized desktop request".into());
        }
        let v: Value = serde_json::from_slice(&raw).map_err(|_| "Invalid desktop request")?;
        let value = if v.get("operation").is_some() {
            name.ok_or("Select a desktop workspace explicitly")?;
            let mut selected = config.clone();
            selected.remote = remote;
            match crate::tui::native::request(&selected, v).await {
                Ok(data) => json!({"ok":true,"data":data}),
                Err(reason) => {
                    let transient = selected.remote.is_none()
                        && matches!(
                            reason.as_str(),
                            super::daemon::SLOW | super::daemon::UNREACHABLE
                        );
                    json!({"ok":false,"message":reason,"transient":transient})
                }
            }
        } else {
            route(&remote.ok_or("Select a paired desktop gateway")?, v).await?
        };
        println!("{value}");
        return Ok(());
    }
    let mut cmd = std::process::Command::new("/usr/bin/open");
    cmd.env_remove("LINK_GATEWAY_TOKEN")
        .env_remove("LINK_GATEWAY_TOKEN_FILE")
        .env_remove("LINK_DESKTOP_REMOTE")
        .env_remove("LINK_DESKTOP_CLI")
        .args(["-n", "-a", "/Applications/Link.app", "--env"])
        .arg(format!("LINK_DATA_DIR={}", config.data_dir.display()));
    if let Some(r) = remote {
        let exe = super::installed_executable().map_err(|_| "CLI unavailable")?;
        cmd.arg("--env")
            .arg(format!("LINK_DESKTOP_REMOTE={}", r.name))
            .arg("--env")
            .arg(format!("LINK_DESKTOP_CLI={}", exe.display()));
    }
    if cmd
        .status()
        .map_err(|_| "Install Link.app on macOS first")?
        .success()
    {
        Ok(())
    } else {
        Err("Cannot open Link.app".into())
    }
}

async fn route(r: &remotes::Resolved, mut request: Value) -> Result<Value, String> {
    let path = request["path"]
        .as_str()
        .ok_or("Missing desktop action")?
        .to_owned();
    let mut body = request["body"].take();
    let base = &r.url;
    let identity = response(r.client.get(format!("{base}/v1/me"))).await?;
    if identity["workspace"] != r.workspace
        || identity["deviceId"] != r.device_id
        || identity["profile"] != r.profile
    {
        return Err("The paired identity changed".into());
    }
    match path.as_str() {
        "/api/gateway/catalog" => {
            let mut v = response(r.client.get(format!("{base}/client/v1/tui"))).await?;
            let subject = identity["subject"].as_str().ok_or("Missing subject")?;
            let workspace = r
                .workspace
                .chars()
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<String>();
            let mut servers = v["servers"].take();
            for s in servers.as_array_mut().ok_or("No paired catalog")? {
                if let (Some(label), Some(account)) = (s["label"].as_str(), s["account"].as_str()) {
                    s["label"] = json!(format!("{label} · {account}"))
                }
            }
            Ok(
                json!({"servers":servers,"revision":v["revision"],"version":env!("CARGO_PKG_VERSION"),
              "endpoint":format!("{base}/mcp/{}",r.profile),"identity":identity,
              "context":format!("{} · {subject} / {} · {workspace}",r.name,r.profile)}),
            )
        }
        "/v1/tools/describe" => {
            response(
                r.client
                    .post(format!("{base}/client/v1/tools/describe"))
                    .json(&body),
            )
            .await
        }
        "/api/gateway/auth/cancel" | "/api/gateway/auth/refresh" => {
            if path.ends_with("refresh") {
                body["mode"] = json!(if body["mode"] == "browser" {
                    "link"
                } else {
                    "auto"
                })
            }
            let mut result = response(r.client.post(format!("{base}{path}")).json(&body)).await?;
            super::gateway::sign_in_url(base, &result["data"])?;
            if let Some(data) = result["data"].as_object_mut() {
                data.retain(|k, _| matches!(k.as_str(), "pendingUntil" | "authUrl" | "state"))
            }
            Ok(result)
        }
        _ => Err("This desktop action is unavailable on paired workspaces".into()),
    }
}
