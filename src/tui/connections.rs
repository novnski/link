//! Scoped service and tool views, with the gateway's current policy and authorization state.
use super::*;
use views::{contains, count, human, rows, val};

pub(super) const MODES: [(&str, &str); 4] = [
    ("approve", "Always run"),
    ("ask", "Require approval"),
    ("block", "Blocked"),
    ("inherit", "Inherit"),
];
pub(super) fn policy(value: &Value) -> &'static str {
    MODES
        .iter()
        .find(|(name, _)| value == name)
        .map_or("Inherit", |v| v.1)
}
pub(super) fn paused(s: &Value) -> bool {
    matches!(
        val(&s["auth"], "state"),
        "expired" | "failed" | "sign_in_required" | "waiting_for_browser" | "exchanging"
    )
}
pub(super) fn status(s: &Value) -> &'static str {
    if s["reviewState"] == "quarantined" {
        "Quarantined"
    } else if s["auth"]["pendingUntil"].is_string() {
        "Waiting for sign-in"
    } else if paused(s) {
        "Sign in needed"
    } else if s["toolCount"] == 0
        || rows(s, "tools")
            .iter()
            .all(|tool| tool["policy"] == "block")
    {
        "No tools"
    } else {
        "Connected"
    }
}
pub(super) fn reason(s: &Value) -> &'static str {
    match val(&s["auth"], "state") {
        "expired" => "Your sign-in expired. Reconnect to resume.",
        "waiting_for_browser" | "exchanging" => "Complete your sign-in in the browser.",
        "sign_in_required" => "Sign in to use this service.",
        _ => "The last sign-in attempt failed. Try again.",
    }
}
fn timestamp(v: &Value) -> String {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.to_utc().format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "Not recorded".into())
}

impl TuiState {
    pub(super) fn app_name(&self, slug: &str) -> String {
        self.apps
            .iter()
            .find(|a| a.id == slug || a.slug == slug)
            .map_or_else(|| human(slug), |a| a.name.clone())
    }
    pub(super) fn service(&self, id: &str) -> Option<&Value> {
        self.services.iter().find(|s| s["address"] == id)
    }
    pub(super) fn tool(&self, id: &str) -> Option<(&Value, &Value)> {
        self.services.iter().find_map(|s| {
            rows(s, "tools")
                .iter()
                .find(|t| t["path"] == id)
                .map(|item| (s, item))
        })
    }
    pub(super) fn selection(&self) -> Option<(&Value, &Value)> {
        let action = || self.document().actions.get(self.view.at).cloned();
        match &self.view.page {
            Page::Tool(path) => self.tool(path),
            Page::SignIn(id) => self.service(id).map(|s| (s, s)),
            Page::Service(id) => self.service(id).map(|s| {
                if let Some(Action::Open(Page::Tool(path))) = action()
                    && let Some((_, item)) = self.tool(&path)
                {
                    (s, item)
                } else {
                    (s, s)
                }
            }),
            Page::Main if self.tab == Tab::Connections => {
                if let Some(Action::Open(Page::Service(id))) = action() {
                    self.service(&id).map(|s| (s, s))
                } else {
                    None
                }
            }
            _ => None,
        }
    }
    pub(super) fn connections_doc(&self, d: &mut Document) {
        if self.services.is_empty() && !self.paired() && !self.detached && self.online {
            d.title(
                "Connect your first app",
                "Add a service and test it here. You can connect a client later.",
            );
            d.row(
                "+",
                "Add a connection",
                "Paste an MCP address or use a trusted local command.",
                "Enter",
                Tone::Accent,
                Action::Open(Page::Setup),
            );
            d.group("Popular services");
            for (name, description, url) in setup::PROVIDERS.into_iter().take(6) {
                d.row(
                    "",
                    name,
                    description,
                    "",
                    Tone::Normal,
                    Action::Setup(setup::Service::Http {
                        slug: name.to_ascii_lowercase(),
                        name: name.into(),
                        url: url.into(),
                    }),
                );
            }
            return;
        }
        d.title(
            "Connections",
            "Inspect a service to see its tools and permissions.",
        );
        d.filter(self);
        let q = &self.view.query.text;
        let mut shown = 0;
        for service in &self.services {
            let id = val(service, "address");
            let name = val(service, "label");
            if !contains(&format!("{name} {id}"), q)
                && !rows(service, "tools")
                    .iter()
                    .any(|t| contains(val(t, "path"), q))
            {
                continue;
            }
            if shown == 0 {
                d.group("Your services");
            }
            let agents = self.service_agents(service);
            let total = service["toolCount"].as_u64().unwrap_or_default() as usize;
            let desc = if !agents.is_empty() {
                agents
            } else {
                format!(
                    "{} · {}",
                    val(service, "transport").to_uppercase(),
                    count(total, "tool")
                )
            };
            let desc = if self.technical {
                format!("{desc} · {id}")
            } else {
                desc
            };
            d.row(
                "",
                name,
                desc,
                status(service),
                if status(service) == "Connected" {
                    Tone::Good
                } else {
                    Tone::Warn
                },
                Action::Open(Page::Service(id.into())),
            );
            shown += 1;
        }
        if shown == 0 {
            d.note(if q.is_empty() {
                "No visible services."
            } else {
                "No matches. Esc clears the filter."
            });
        }
        if !self.paired() || !self.services.is_empty() {
            d.group("Setup");
            d.row(
                "+",
                "Add a connection",
                "Save and test a service independently.",
                "Start →",
                Tone::Normal,
                Action::Open(Page::Setup),
            );
        }
        if self.paired() {
            d.note("Access is read only. Your team controls service permissions.");
        }
    }
    pub(super) fn service_doc(&self, d: &mut Document, id: &str) {
        let Some(s) = self.service(id) else {
            d.missing("Connection");
            return;
        };
        let label = val(s, "label");
        d.crumb("Connections", label);
        d.title(
            label,
            format!(
                "{} · {} · {}",
                status(s),
                library::account(s),
                count(
                    rows(s, "tools")
                        .iter()
                        .filter(|t| t["policy"] != "block")
                        .count(),
                    "tool"
                )
            ),
        );
        if let Some(name) = s["addedBy"].as_str() {
            let by = if name == "local" {
                if self.paired() {
                    "Gateway owner"
                } else {
                    "You"
                }
            } else {
                name
            };
            d.fact("Added by", by)
        }
        if paused(s) && s["auth"]["canRefresh"] == true {
            d.row(
                "!",
                format!("Reconnect {label}"),
                reason(s),
                "Sign in →",
                Tone::Warn,
                Action::Open(Page::SignIn(id.into())),
            );
        }
        d.filter(self);
        d.group("Available tools");
        let q = &self.view.query.text;
        let mut n = 0;
        for t in rows(s, "tools") {
            let path = val(t, "path");
            if !contains(&format!("{label} {path}"), q) {
                continue;
            }
            let changed = t["changed"] == true;
            let has = t["override"].is_string();
            let description = if self.advanced() {
                path
            } else if changed {
                "Description or schema changed"
            } else if has {
                "Explicit rule"
            } else {
                ""
            };
            let tag = if changed {
                "Review changes"
            } else {
                policy(&t["policy"])
            };
            d.row(
                if changed { "!" } else { "›" },
                val(t, "name"),
                description,
                tag,
                if tag == "Always run" {
                    Tone::Good
                } else {
                    Tone::Warn
                },
                Action::Open(Page::Tool(path.into())),
            );
            n += 1;
        }
        if n == 0 {
            d.note(if q.is_empty() {
                "No tools available."
            } else {
                "No matching tools. Esc clears the filter."
            });
        }
        d.group("Connection");
        d.row(
            "",
            "Test connection",
            "List tools without running one.",
            "a",
            Tone::Normal,
            Action::Library("probe", json!(id)),
        );
        if !self.paired() && !self.detached && s["generation"].is_i64() {
            d.row(
                "",
                "Change icon",
                "Choose a local mark or automatic recognition.",
                "o",
                Tone::Normal,
                Action::Library("icon", json!(id)),
            );
        }
        d.group("Access");
        if !self.paired() && s["capabilities"]["access"] == true {
            d.row(
                "",
                "Default access",
                policy(&s["override"]),
                "Edit →",
                Tone::Muted,
                Action::Open(Page::Policy(id.into(), s["override"].clone())),
            );
        }
        d.row(
            "",
            format!("Use {label} in a client"),
            "Client setup is optional.",
            "Clients →",
            Tone::Normal,
            Action::Go(Tab::Agents),
        );
        if s["auth"]["canRefresh"] == true {
            d.row(
                "",
                "Sign-in details",
                "Renew or cancel a sign-in.",
                "Inspect →",
                Tone::Normal,
                Action::Open(Page::SignIn(id.into())),
            );
        }
        if self.advanced() {
            d.fact("Address", id);
            d.fact("Transport", val(s, "transport"));
            if let Some(owner) = s["account"].as_str() {
                d.fact("Link identity", owner)
            }
            if let Some(scope) = s["scope"].as_str() {
                d.fact("Scope", scope)
            }
            d.fact("Default access", policy(&s["override"]));
            auth_facts(d, &s["auth"]);
        } else {
            d.buttons(vec![("Service details", Action::Toggle, false)]);
        }
    }
    pub(super) fn policy_doc(&self, d: &mut Document, target: &str) {
        d.crumb("Connections", "Access");
        d.title("Change access", target);
        for (i, (action, label)) in MODES.iter().enumerate() {
            d.row(
                "",
                format!("{}  {label}", i + 1),
                "",
                "",
                if i == 2 { Tone::Warn } else { Tone::Normal },
                Action::Rule(action),
            );
        }
        d.note("Enter saves the selected rule. Esc leaves access unchanged.");
    }
    pub(super) fn tool_doc(&self, d: &mut Document, path: &str) {
        let Some((s, t)) = self.tool(path) else {
            d.missing("Tool");
            return;
        };
        d.crumb("Connections", val(s, "label"));
        d.title(val(t, "name"), val(&self.view.info, "description"));
        d.fact("Service", val(s, "label"));
        d.fact("Permission", policy(&t["policy"]));
        d.fact(
            "Policy source",
            if t["override"].is_string() {
                "Explicit rule"
            } else {
                "Inherited"
            },
        );
        if let Some(v) = t["inherited"].as_str() {
            d.fact("Inherited", policy(&json!(v)));
        }
        if t["changed"] == true {
            d.warn("The tool definition changed. Review both versions before approving a call.");
            d.quote("Before", t["previous"].to_string());
            d.quote("After", t["current"].to_string());
        }
        if self.advanced() {
            d.quote(path, val(&self.view.info, "signature"));
            d.fact("Kind", val(t, "kind"));
        }
        let mut b = vec![("Back", Action::Back, false)];
        if !self.technical {
            b.push((
                if self.view.more {
                    "Hide details"
                } else {
                    "Tool details"
                },
                Action::Toggle,
                false,
            ));
        }
        if !self.paired() && s["capabilities"]["access"] == true {
            b.push((
                "Edit access",
                Action::Open(Page::Policy(path.into(), t["override"].clone())),
                false,
            ));
        }
        d.buttons(b);
        if self.paired() {
            d.note("Access is read only.");
        }
    }
    pub(super) fn sign_in_doc(&self, d: &mut Document, id: &str) {
        let Some(s) = self.service(id) else {
            d.missing("Connection");
            return;
        };
        let auth = &s["auth"];
        let name = val(s, "label");
        d.title(
            format!("Reconnect {name}"),
            if paused(s) { reason(s) } else { status(s) },
        );
        d.quote(
            format!("{} · {name}", self.workspace()),
            "Sign-in restores the existing connection. Tool permissions stay the same.",
        );
        auth_facts(d, auth);
        if !self.gateway {
            d.warn("Start the gateway with mlink service start to renew credentials.");
        }
        if self.gateway && auth["canRefresh"] == true {
            let mut buttons = Vec::new();
            if auth["pendingUntil"].is_string() {
                buttons.push(("Cancel sign-in", Action::Manage(id.into(), "cancel"), false));
            } else {
                buttons.push(("Sign in", Action::Manage(id.into(), "browser"), true));
                if auth["canRefreshSilently"] == true {
                    buttons.push(("Renew", Action::Manage(id.into(), "auto"), false));
                }
            }
            buttons.push(("Go back", Action::Back, false));
            d.buttons(buttons);
        } else {
            d.buttons(vec![("Go back", Action::Back, false)]);
        }
    }
}
fn auth_facts(d: &mut Document, a: &Value) {
    if a["canRefresh"] == true {
        if a["lastRefreshedAt"].is_null() && a["lastVerifiedAt"].is_string() {
            d.fact("Last verified", timestamp(&a["lastVerifiedAt"]));
        } else {
            d.fact("Last refreshed", timestamp(&a["lastRefreshedAt"]));
        }
        if a["expiresAt"].is_string() {
            d.fact("Expires", timestamp(&a["expiresAt"]));
        }
        if a["pendingUntil"].is_string() {
            d.fact("Waiting until", timestamp(&a["pendingUntil"]));
        }
        if let Some(last) = a["lastFailure"].as_str() {
            d.warn(format!("Last attempt · {}", last.replace('_', " ")));
        }
    }
}
