use super::*;
use crate::gateway::access;
use crate::tui::terminal_text;
use serde_json::json;
use std::time::Duration;

#[derive(Subcommand, Debug)]
pub enum AuthAction {
    /// Show supported renewal methods, last success, and expiry.
    Status {
        connection: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Renew silently or request a browser handoff.
    Refresh {
        connection: String,
        #[arg(long, conflicts_with = "silent")]
        browser: bool,
        #[arg(long, conflicts_with_all=["browser","silent"])]
        link: bool,
        #[arg(long)]
        silent: bool,
        #[arg(long)]
        wait: bool,
        #[arg(long)]
        json: bool,
    },
    /// Cancel pending browser sign-in.
    Cancel {
        connection: String,
        #[arg(long)]
        json: bool,
    },
}
fn matches(v: &Value, selector: &str) -> bool {
    let address = v["address"].as_str().unwrap_or("");
    address == selector
        || address.trim_start_matches("tools.") == selector
        || address.split('.').nth(1) == Some(selector)
}
pub async fn get(http: &reqwest::Client, uri: String) -> Result<Value, String> {
    http.get(uri)
        .send()
        .await
        .map_err(|_| "Cannot reach Link")?
        .error_for_status()
        .map_err(|_| "Link rejected the request")?
        .json()
        .await
        .map_err(|_| "Invalid response from Link".into())
}
/// Link issues one opaque capability segment, never an arbitrary redirect.
pub(crate) fn sign_in_url<'a>(base: &str, row: &'a Value) -> Result<Option<&'a str>, String> {
    if row["authUrl"].is_null() {
        return Ok(None);
    }
    let invalid = "Invalid gateway sign-in URL";
    let link = row["authUrl"].as_str().ok_or(invalid)?;
    let prefix = format!("{}/oauth/start/", base.trim_end_matches('/'));
    let handle = link.strip_prefix(&prefix).ok_or(invalid)?;
    let url = url::Url::parse(link).map_err(|_| invalid)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || link.chars().any(char::is_whitespace)
        || terminal_text(link) != link
        || handle.is_empty()
        || !handle
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(invalid.into());
    }
    Ok(Some(link))
}

pub async fn auth(config: &Config, base: &str, action: AuthAction) -> Result<(), String> {
    let client = access::client(config, base).await?;
    // A local operator can talk to loopback while the browser uses the
    // explicitly configured public HTTPS origin. Never learn it from a reply.
    let origin = config
        .public_origin
        .as_ref()
        .filter(|_| {
            config.remote.is_none() && daemon::read_service_url(config).as_deref() == Some(base)
        })
        .map_or(base, |public| public.base.as_str());
    let (op, selector, mode, wait, machine) = match action {
        AuthAction::Status { connection, json } => ("status", connection, "auto", false, json),
        AuthAction::Refresh {
            connection,
            browser,
            link,
            silent,
            wait,
            json,
        } => (
            "refresh",
            Some(connection),
            if link {
                "link"
            } else if silent {
                "silent"
            } else if browser {
                "browser"
            } else {
                "auto"
            },
            wait,
            json,
        ),
        AuthAction::Cancel { connection, json } => {
            ("cancel", Some(connection), "auto", false, json)
        }
    };
    let path = format!("{}/api/gateway/auth", base.trim_end_matches('/'));
    let mut data = get(&client, format!("{path}/status")).await?;
    let select = |v: &Value| -> Vec<Value> {
        v["connections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| selector.as_ref().is_none_or(|name| matches(c, name)))
            .cloned()
            .collect()
    };
    let mut rows = select(&data);
    if selector.is_some() && rows.len() != 1 {
        return Err("Choose an exact address from mlink connections".into());
    }
    if op != "status" {
        let result: Value = client
            .post(format!("{path}/{op}"))
            .json(&json!({"address":rows[0]["address"],"mode":mode}))
            .send()
            .await
            .map_err(|_| "Cannot reach Link")?
            .error_for_status()
            .map_err(|_| "Link rejected the request")?
            .json()
            .await
            .map_err(|_| "Invalid response")?;
        if result["ok"] != true {
            return Err(terminal_text(
                result["error"]["code"].as_str().unwrap_or("refresh_failed"),
            ));
        }
        rows = vec![result["data"].clone()];
        if wait && let Some(url) = sign_in_url(origin, &rows[0])? {
            eprintln!("Open {url}")
        }
        while wait && rows[0]["pendingUntil"].is_string() {
            let after = data["revision"].as_str().unwrap_or_default();
            let mut status =
                url::Url::parse(&format!("{path}/status")).map_err(|_| "Invalid server URL")?;
            status.query_pairs_mut().append_pair("after", after);
            data = tokio::time::timeout(Duration::from_secs(25), get(&client, status.into()))
                .await
                .map_err(|_| "Status timed out")??;
            rows = select(&data);
            if rows.len() != 1 {
                return Err("Connection changed during sign-in".into());
            }
        }
    }
    for row in &rows {
        sign_in_url(origin, row)?;
    }
    if machine {
        print_json(&json!({"connections":rows}));
    } else {
        for row in &rows {
            println!(
                "{}  {}",
                terminal_text(row["address"].as_str().unwrap_or_default()),
                terminal_text(row["state"].as_str().unwrap_or_default()).replace('_', " ")
            );
            if row["canRefresh"] != true {
                continue;
            }
            if let Some(ts) = row["lastVerifiedAt"]
                .as_str()
                .filter(|_| row["lastRefreshedAt"].is_null())
            {
                println!("  Last verified    {}", terminal_text(ts));
            } else {
                println!(
                    "  Last refreshed   {}",
                    terminal_text(row["lastRefreshedAt"].as_str().unwrap_or("Not recorded"))
                );
            }
            if let Some(exp) = row["expiresAt"].as_str() {
                println!("  Token expires    {}", terminal_text(exp));
            }
            if let Some(url) = row["authUrl"].as_str() {
                println!("  Open {url}")
            } else if row["pendingUntil"].is_string() {
                println!(
                    "  Complete sign-in on the machine running Link. Check mlink auth status for the result."
                );
            }
            if let Some(e) = row["lastFailure"].as_str() {
                println!("  Last attempt     {}", terminal_text(e).replace('_', " "));
            }
        }
    }
    if op == "refresh" && rows[0]["lastFailure"].is_string() {
        return Err("Renewal failed".into());
    }
    Ok(())
}
pub async fn post(
    http: &reqwest::Client,
    url: &str,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    let mut result: Value = http
        .post(format!("{}/api/gateway/{op}", url.trim_end_matches('/')))
        .json(&args)
        .send()
        .await
        .map_err(|_| "Cannot reach Link")?
        .error_for_status()
        .map_err(|_| "Gateway rejected request")?
        .json()
        .await
        .map_err(|_| "Invalid response")?;
    if result["ok"] != true {
        return Err(result["error"]["message"]
            .as_str()
            .unwrap_or("Operation failed")
            .to_owned());
    }
    Ok(result["data"].take())
}
