//! Human review and final confirmation. Never select a request by list index
//! after a refresh. The server still owns expiry, policy checks and execution.
use super::*;
use views::{human, rows, val};

pub(super) fn redacted(input: &Value) -> Value {
    let mut masked = input.clone();
    fn hide(v: &mut Value) {
        match v {
            Value::Object(m) => {
                for (k, v) in m {
                    let field = k.to_ascii_lowercase().replace(['-', '_'], "");
                    if [
                        "password",
                        "secret",
                        "token",
                        "apikey",
                        "authorization",
                        "cookie",
                        "credential",
                        "privatekey",
                    ]
                    .iter()
                    .any(|k| field.contains(k))
                    {
                        *v = json!("[redacted]");
                    } else {
                        hide(v)
                    }
                }
            }
            Value::Array(a) => a.iter_mut().for_each(hide),
            _ => {}
        }
    }
    hide(&mut masked);
    masked
}
fn preview(input: &Value) -> String {
    serde_json::to_string_pretty(&redacted(input)).unwrap_or_default()
}

impl TuiState {
    pub(super) fn request(&self, id: &str) -> Option<&PendingSummary> {
        self.approvals.iter().find(|p| p.request_id == id)
    }
    pub(super) fn request_title(&self, p: &PendingSummary) -> String {
        let app = self.app_name(&p.app);
        let name = p.tool.rsplit('.').next().unwrap_or(&p.tool);
        if matches!(name, "create_issue" | "createIssue") && app.eq_ignore_ascii_case("github") {
            return "Create a GitHub issue".into();
        }
        if p.status == "input-required" {
            format!("Input for {app} · {}", human(name))
        } else {
            format!("{} · {app}", human(name))
        }
    }
    pub(super) fn request_summary(&self, p: &PendingSummary) -> String {
        let title = val(&p.input, "title");
        let text = if title.is_empty() { &p.message } else { title };
        let repo = val(&p.input, "repository");
        if repo.is_empty() {
            text.to_owned()
        } else {
            format!("{text} · {repo}")
        }
    }
    pub(super) fn approvals_doc(&self, d: &mut Document) {
        if self.approvals.is_empty() {
            d.title("Approvals", "No pending approvals or input requests.");
            d.buttons(vec![
                ("View activity", Action::Go(Tab::Activity), false),
                ("Home", Action::Go(Tab::Home), false),
            ]);
        } else {
            d.title(
                "Approvals",
                "Review what each agent wants to do before it runs.",
            );
            d.group("Waiting for you");
            for p in &self.approvals {
                let mut desc = self.request_summary(p);
                if self.technical {
                    desc = format!("{desc} · {}", p.request_id)
                }
                d.row(
                    "!",
                    self.request_title(p),
                    desc,
                    "Review →",
                    Tone::Warn,
                    Action::Open(Page::Review(p.request_id.clone())),
                );
            }
        }
        if !self.paired() {
            d.note("Press c to review clearing session approvals.");
        }
    }
    fn review_contents(&self, d: &mut Document, p: &PendingSummary) {
        let data = &p.input;
        let requester = self.requesters.get(&p.request_id).unwrap_or(&self.identity);
        let aliases = rows(requester, "accounts")
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if !aliases.is_empty() {
            d.fact("Accounts", aliases.join(", "));
        }
        let mut rest = redacted(data);
        if let Some(obj) = rest.as_object_mut() {
            for (key, name) in [
                ("repository", "Repository"),
                ("owner", "Owner"),
                ("repo", "Repository"),
                ("project", "Project"),
                ("channel", "Channel"),
                ("target", "Target"),
                ("visibility", "Visibility"),
            ] {
                if let Some(text) = obj.get(key).and_then(Value::as_str) {
                    d.fact(name, text);
                    obj.remove(key);
                }
            }
            if let Some(title) = data["title"].as_str() {
                d.quote(title, val(data, "body"));
                obj.remove("title");
                if data["body"].is_string() {
                    obj.remove("body");
                }
            }
        }
        if let Some(fields) = rest.as_object() {
            for (key, value) in fields {
                let text = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| preview(value));
                if value.is_array() || value.is_object() {
                    d.quote(human(key), text);
                } else {
                    d.fact(human(key), text);
                }
            }
        } else if !rest.is_null() {
            d.quote("Request data", preview(&rest));
        }
        if p.status == "input-required" {
            d.quote("Requested fields", crate::schema::render_ts_type(&p.schema));
        } else if data["visibility"] == "public" {
            d.warn("The requester marked this content as public.");
        } else {
            d.warn("Approval lets this tool run with its current account and permissions.");
        }
    }
    pub(super) fn review_doc(&self, d: &mut Document, id: &str) {
        let Some(p) = self.request(id) else {
            d.missing("Request");
            return;
        };
        d.crumb("Approvals", format!("{} pending", self.approvals.len()));
        let who = self.requesters.get(id).unwrap_or(&self.identity);
        let subject = val(who, "subject");
        let device = val(who, "device");
        let context = if !subject.is_empty() && !device.is_empty() {
            format!("{subject} requested this through {device}.")
        } else if let Some(profile) = who["profile"].as_str() {
            format!("Requested through profile {profile}.")
        } else if self.paired() {
            "Request from this device.".into()
        } else {
            "Requested through the local gateway.".into()
        };
        d.title(self.request_title(p), context);
        if !p.message.is_empty() {
            d.note(&p.message);
        }
        self.review_contents(d, p);
        if self.advanced() {
            d.fact("Tool", &p.target);
            d.fact("Request ID", &p.request_id);
            if let Some(dt) = chrono::DateTime::from_timestamp_millis(p.expires_at) {
                d.fact("Expires", dt.format("%H:%M:%S UTC").to_string());
            }
        }
        let mut buttons = Vec::new();
        if self.paired() {
            d.note("Complete approvals in a separate reviewer session. This device cannot approve its own requests.");
            buttons.push(("Back", Action::Back, false));
        } else {
            let decision = |scope| Action::Open(Page::Confirm(Decision::Review(id.into(), scope)));
            if p.status == "input-required" {
                buttons.push((
                    "Provide input",
                    Action::Open(Page::Answer(id.to_owned())),
                    true,
                ));
            } else {
                buttons.push(("Allow once", decision("once"), true));
            }
            buttons.push(("Decline", decision("decline"), false));
        }
        if !self.technical {
            buttons.push((
                if self.view.more {
                    "Hide details"
                } else {
                    "Tool details"
                },
                Action::Toggle,
                false,
            ));
        }
        d.buttons(buttons);
        if !self.paired() {
            d.note("You’ll confirm your decision on the next screen.");
            if p.status == "approval-required" {
                d.note("s  Allow for session     w  Always allow");
            }
        }
    }
    pub(super) fn answer_doc(&self, d: &mut Document, id: &str) {
        let Some(p) = self.request(id) else {
            d.missing("Request");
            return;
        };
        d.crumb("Approvals", "Provide input");
        d.title(
            &p.message,
            "Enter a JSON object. Never enter passwords or tokens here.",
        );
        d.quote("Requested fields", crate::schema::render_ts_type(&p.schema));
        d.field("JSON object", &self.view.query);
        d.buttons(vec![(
            "Review answer",
            Action::Open(Page::Confirm(Decision::Review(id.into(), "input"))),
            true,
        )]);
    }
    pub(super) fn confirm_doc(&self, d: &mut Document, decision: &Decision) {
        let mut cancel = "Cancel";
        let label = match decision {
            Decision::Review(id, scope) => {
                let Some(p) = self.request(id) else {
                    d.missing("Request");
                    return;
                };
                cancel = "Go back";
                d.crumb("Approvals", "Final check");
                let (title, note, label) = match *scope {
                    "decline" => (
                        "Decline this request?",
                        "Future requests can still be reviewed.",
                        "Decline request",
                    ),
                    "session" => (
                        "Allow for this session?",
                        "Further calls to this tool in the same profile and deployment can run until the grant expires.",
                        "Allow for session",
                    ),
                    "always" => (
                        "Always allow this tool?",
                        "Further calls in this profile can run until the grant is cleared or the deployment changes.",
                        "Always allow",
                    ),
                    "input" => (
                        "Submit this answer?",
                        "Only this request will receive the answer.",
                        "Submit answer",
                    ),
                    _ => (
                        "Allow this request once?",
                        "This grants permission for this request only.",
                        "Allow once",
                    ),
                };
                d.title(title, self.request_title(p));
                self.review_contents(d, p);
                if *scope == "input" {
                    d.quote("Your answer", preview(&self.view.info));
                }
                d.note(note);
                label
            }
            Decision::Clear => {
                d.title(
                    "Clear session approvals?",
                    "Timed grants for every profile will be cleared. Permanent grants will remain.",
                );
                "Clear session"
            }
            Decision::Disconnect(agent) => {
                d.title(
                    "Disconnect this agent?",
                    format!(
                        "Remove the managed Link connection from {} on this computer.",
                        setup::label(agent)
                    ),
                );
                d.note("Unrelated client settings stay in place. Managed skill files follow the normal disconnect rules.");
                "Disconnect"
            }
            Decision::Access {
                agent, grant, add, ..
            } => {
                let name = setup::label(agent);
                match grant {
                    Grant::Service(id) => {
                        let Some(s) = self.service(id) else {
                            d.missing("Connection");
                            return;
                        };
                        let label = val(s, "label");
                        d.title(
                            if *add {
                                "Grant access?"
                            } else {
                                "Remove access?"
                            },
                            if *add {
                                format!("{name} will be able to use {label}.")
                            } else {
                                format!("{name} will lose access to {label}.")
                            },
                        );
                        d.quote(label, id);
                        d.note("Other agent profiles will keep their current permissions.");
                        if *add {
                            "Grant access"
                        } else {
                            "Remove access"
                        }
                    }
                    Grant::Skill(key) => {
                        d.title(
                            if *add {
                                "Enable skill?"
                            } else {
                                "Disable skill?"
                            },
                            format!("Change which instructions {name} receives from Link."),
                        );
                        d.quote(key, "Tool permissions stay unchanged.");
                        if *add {
                            "Enable skill"
                        } else {
                            "Disable skill"
                        }
                    }
                    Grant::Writes => {
                        d.title(
                            if *add {
                                "Allow changes?"
                            } else {
                                "Make this agent read only?"
                            },
                            format!("Applies to all services in the {name} profile."),
                        );
                        if *add {
                            d.warn("Service policies apply. Some tools can make changes without a prompt.");
                            "Allow changes"
                        } else {
                            "Read only"
                        }
                    }
                }
            }
        };
        d.buttons(vec![
            (cancel, Action::Back, false),
            (label, Action::Apply, true),
        ]);
    }
}
