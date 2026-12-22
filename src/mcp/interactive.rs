//! Native form requests are correlated to the initiating RPC. The client
//! answers the form, but cannot promote it to an administrator grant.
use crate::engine::LinkEngine;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};

#[derive(Default)]
pub struct Bridge {
    pub enabled: bool,
    capable: bool,
    url: bool,
    form: bool,
    handoffs: HashMap<String, Value>,
    waiting: HashMap<String, (Value, String)>,
}
impl Bridge {
    pub fn acknowledge(&mut self, v: &Value) -> Option<Value> {
        if v.get("method").is_some() {
            return None;
        }
        let id = self.handoffs.remove(v["id"].as_str()?)?;
        let state = if v["result"]["action"] == "accept" {
            "waiting_for_browser"
        } else {
            "cancelled"
        };
        Some(
            json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":state}],"structuredContent":{"state":state}}}),
        )
    }
    pub fn input(&mut self, mut v: Value) -> Value {
        if !self.enabled {
            return v;
        }
        if v["method"] == "initialize" {
            let c = &v["params"]["capabilities"]["elicitation"];
            self.capable = c.is_object();
            self.url = c["url"].is_object();
            self.form = c["form"].is_object() || c.as_object().is_some_and(|o| o.is_empty());
            self.handoffs.clear();
            self.waiting.clear();
        } else if v["method"] == "notifications/cancelled" {
            let id = &v["params"]["requestId"];
            self.waiting
                .retain(|key, (original, _)| original != id && id != key.as_str());
            self.handoffs
                .retain(|key, original| original != id && id != key.as_str());
        } else if v.is_object() && v.get("method").is_none() {
            if let Some((original, request)) =
                v["id"].as_str().and_then(|id| self.waiting.remove(id))
            {
                let reply = if v["result"].is_object() {
                    v["result"].take()
                } else {
                    json!({"action":"cancel"})
                };
                v = json!({"jsonrpc":"2.0","id":original,"method":"tools/call","params":{"name":"resume","arguments":{"requestId":request,"response":reply}}});
            }
        } else if v["method"] == "tools/call" && !self.capable {
            v["method"] = json!("native_requires_client_elicitation_capability");
        }
        v
    }
    pub fn output(&mut self, mut v: Value, local: bool) -> Value {
        if !self.enabled || !self.capable {
            return v;
        }
        hide_resume(&mut v);
        if v.is_array() {
            return v;
        }
        let hint = &v["result"]["_meta"]["link/consent"];
        if self.url && hint["url"].is_string() && self.handoffs.len() < 128 {
            let id = crate::ids::new_call_id();
            self.handoffs.insert(id.clone(), v["id"].clone());
            return json!({"jsonrpc":"2.0","id":id,"method":"elicitation/create","params":{"mode":"url","url":hint["url"],"message":hint["message"],"elicitationId":crate::ids::new_call_id()}});
        }
        if !self.form {
            return v;
        }
        let pending = &v["result"]["structuredContent"];
        if self.waiting.len() >= 128
            || (pending["status"] == "approval-required"
                && (!local
                    || pending["invocation"]["owner"]
                        .as_str()
                        .is_some_and(|owner| owner != "local")))
        {
            return v;
        }
        if let Some(request) = pending["requestId"]
            .as_str()
            .filter(|_| pending["elicitation"].is_object())
        {
            let id = crate::ids::new_call_id();
            self.waiting
                .insert(id.clone(), (v["id"].clone(), request.into()));
            return json!({"jsonrpc":"2.0","id":id,"method":"elicitation/create","params":pending["elicitation"]});
        }
        v
    }
}

fn hide_resume(packet: &mut Value) {
    let replies = match packet {
        Value::Array(items) => items.as_mut_slice(),
        _ => std::slice::from_mut(packet),
    };
    for reply in replies {
        if let Some(list) = reply
            .pointer_mut("/result/tools")
            .and_then(Value::as_array_mut)
        {
            list.retain(|t| t["name"] != "resume")
        }
    }
}

type Pending = HashMap<(String, String), (Value, oneshot::Sender<Value>)>;
struct Session {
    created: Instant,
    url: bool,
    form: bool,
}
#[derive(Default)]
pub struct Interactive {
    sessions: Mutex<HashMap<(String, String), Session>>,
    answers: Mutex<Pending>,
}
impl Interactive {
    pub(super) fn close(&self, binding: &str, id: &str) {
        if self
            .sessions
            .lock()
            .unwrap()
            .remove(&(binding.into(), id.into()))
            .is_some()
        {
            self.answers
                .lock()
                .unwrap()
                .retain(|(session, _), _| session != id);
        }
    }
}

pub async fn native_http(
    engine: LinkEngine,
    route: &str,
    payload: Value,
    headers: &axum::http::HeaderMap,
) -> Response {
    let interactive = &engine.gateway.interactive;
    let profile = engine.scope_id().to_owned();
    let session = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    if payload["method"] == "initialize" {
        if !payload["params"]["capabilities"]["elicitation"].is_object() {
            return (
                StatusCode::BAD_REQUEST,
                "Native mode requires elicitation capability",
            )
                .into_response();
        }
        let caps = &payload["params"]["capabilities"]["elicitation"];
        let details = Session {
            created: Instant::now(),
            url: caps["url"].is_object(),
            form: caps["form"].is_object() || caps.as_object().is_some_and(|v| v.is_empty()),
        };
        let result = super::protocol::handle_mcp_payload(&engine, payload).await;
        if !result
            .as_ref()
            .is_some_and(|v| v["result"]["protocolVersion"].is_string())
        {
            return match result {
                Some(v) => axum::Json(v).into_response(),
                None => StatusCode::BAD_REQUEST.into_response(),
            };
        }
        let mut sessions = interactive.sessions.lock().unwrap();
        sessions.retain(|_, when| when.created.elapsed() < Duration::from_secs(3600));
        if sessions.len() >= 256 {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        let Ok(id) = super::subscriptions::register(&engine, route) else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        sessions.insert((profile, id.clone()), details);
        return ([("mcp-session-id", id)], axum::Json(result)).into_response();
    }
    if !super::subscriptions::registered(&engine, route, headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some((url, form)) = interactive
        .sessions
        .lock()
        .unwrap()
        .get(&(profile, session.clone()))
        .filter(|v| v.created.elapsed() < Duration::from_secs(3600))
        .map(|s| (s.url, s.form))
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if payload["method"] == "notifications/cancelled" {
        let id = &payload["params"]["requestId"];
        interactive
            .answers
            .lock()
            .unwrap()
            .retain(|(sid, key), (original, _)| {
                *sid != session || (original != id && id != key.as_str())
            });
        return StatusCode::ACCEPTED.into_response();
    }
    if payload.is_object() && payload.get("method").is_none() {
        let k = (session, payload["id"].as_str().unwrap_or("").to_owned());
        if let Some((_, tx)) = interactive.answers.lock().unwrap().remove(&k) {
            let _ = tx.send(payload);
            return StatusCode::ACCEPTED.into_response();
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    if payload["method"] != "tools/call" {
        let Some(mut result) = super::protocol::handle_mcp_payload(&engine, payload).await else {
            return StatusCode::ACCEPTED.into_response();
        };
        hide_resume(&mut result);
        return axum::Json(result).into_response();
    }
    if !headers
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.contains("text/event-stream"))
    {
        return (
            StatusCode::BAD_REQUEST,
            "Native prompts require text/event-stream",
        )
            .into_response();
    }
    let Ok(activity) = crate::backup::activity(&engine.config.data_dir) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let mut engine = engine;
    engine.activity = Some(std::sync::Arc::new(activity));
    let Ok(lease) = engine.open_stream() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let (tx, rx) = mpsc::channel::<String>(4);
    tokio::spawn(async move {
        let _lease = lease;
        let mut bridge = Bridge {
            enabled: true,
            capable: true,
            url,
            form,
            ..Default::default()
        };
        let original = payload["id"].clone();
        let mut packet = payload;
        while let Some(result) = super::protocol::handle_mcp_payload(&engine, packet).await {
            let next = bridge.output(result, engine.actor.is_none());
            let frame = format!("event: message\ndata: {next}\n\n");
            if next["method"] != "elicitation/create" {
                let _ = tx.send(frame).await;
                break;
            }
            let k = (
                session.clone(),
                next["id"].as_str().unwrap_or("").to_owned(),
            );
            let (reply, receive) = oneshot::channel();
            engine
                .gateway
                .interactive
                .answers
                .lock()
                .unwrap()
                .insert(k.clone(), (original.clone(), reply));
            let answer = if tx.send(frame).await.is_ok() {
                tokio::select! {
                    value=receive=>value.ok(),
                    _=tokio::time::sleep(Duration::from_secs(900))=>None,
                    _=tx.closed()=>None,
                    _=engine.gateway.shutdown()=>None,
                    _=async{
                        loop{
                            tokio::time::sleep(Duration::from_millis(250)).await;
                            if engine.revalidate().is_err(){break}
                        }
                    }, if engine.actor.is_some()=>None
                }
            } else {
                None
            };
            engine
                .gateway
                .interactive
                .answers
                .lock()
                .unwrap()
                .remove(&k);
            let Some(answer) = answer else { break };
            if let Some(ack) = bridge.acknowledge(&answer) {
                let _ = tx.send(format!("event: message\ndata: {ack}\n\n")).await;
                break;
            }
            packet = bridge.input(answer);
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut r| async {
        r.recv()
            .await
            .map(|s| (Ok::<_, std::convert::Infallible>(s), r))
    });
    (
        [("content-type", "text/event-stream")],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn form_waits_are_bounded_cancellable_and_not_actor_approvals() {
        let mut bridge = Bridge {
            enabled: true,
            capable: true,
            form: true,
            ..Default::default()
        };
        let pause = json!({"id":7,"result":{"structuredContent":{"requestId":"apr_123","status":"approval-required","elicitation":{"mode":"form"}}}});
        assert_eq!(bridge.output(pause.clone(), false), pause);
        for _ in 0..130 {
            bridge.output(pause.clone(), true);
        }
        assert_eq!(bridge.waiting.len(), 128);
        bridge.input(json!({"method":"notifications/cancelled","params":{"requestId":7}}));
        assert!(bridge.waiting.is_empty());
    }
}
