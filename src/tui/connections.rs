//! Connection browser for the shared Link gateway.
use super::*;
use tokio::sync::mpsc::{Receiver, Sender, channel};
const MODES: [(&str, &str); 4] = [
    ("approve", "Always run"),
    ("ask", "Require approval"),
    ("block", "Blocked"),
    ("inherit", "Inherit"),
];

fn policy(val: &Value) -> &'static str {
    MODES
        .iter()
        .find(|(key, _)| val == key)
        .map(|(_, name)| *name)
        .unwrap_or("Inherit")
}
fn clean(v: &Value) -> String {
    v.as_str()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}
fn timestamp(v: &Value) -> String {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "—".to_string())
}
fn frame_box(title: impl Into<String>, active: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(Style::default().fg(if active {
            Color::LightCyan
        } else {
            Color::DarkGray
        }))
        .title(Span::styled(
            format!(" {} ", title.into()),
            Style::default().fg(if active {
                Color::LightCyan
            } else {
                Color::Gray
            }),
        ))
}
fn draw_list(
    frame: &mut Frame,
    area: Rect,
    items: Vec<ListItem>,
    selected: usize,
    title: String,
    active: bool,
) {
    let mut state = ListState::default();
    if !items.is_empty() {
        state.select(Some(selected));
    }
    frame.render_stateful_widget(
        List::new(items)
            .block(frame_box(title, active))
            .highlight_symbol("› ")
            .highlight_style(
                Style::default()
                    .bg(if active {
                        Color::Rgb(39, 69, 99)
                    } else {
                        Color::Rgb(40, 45, 55)
                    })
                    .add_modifier(Modifier::BOLD),
            ),
        area,
        &mut state,
    );
}
pub(super) struct Browser {
    pub servers: Vec<Value>,
    visible: Vec<usize>,
    tools: Vec<usize>,
    search: GraphemeInput,
    editing: bool,
    in_tools: bool,
    selected: usize,
    tool: usize,
    details: Option<(String, u16)>,
    pub access: Option<(String, Value, usize)>,
    pub busy: bool,
    tx: Sender<String>,
    pub results: Receiver<String>,
}
impl Browser {
    pub fn new() -> Self {
        let (tx, results) = channel(2);
        Self {
            servers: vec![],
            visible: vec![],
            tools: vec![],
            search: GraphemeInput::default(),
            editing: false,
            in_tools: false,
            selected: 0,
            tool: 0,
            details: None,
            access: None,
            busy: false,
            tx,
            results,
        }
    }
    fn server(&self) -> &Value {
        self.visible
            .get(self.selected)
            .and_then(|i| self.servers.get(*i))
            .unwrap_or(&Value::Null)
    }
    fn current(&self) -> &Value {
        if self.in_tools {
            self.tools
                .get(self.tool)
                .map(|i| &self.server()["tools"][*i])
                .unwrap_or(&Value::Null)
        } else {
            self.server()
        }
    }
    fn filter(&mut self, previous: &str, tool: &str) {
        let q = self.search.text.trim().to_lowercase();
        let matches = |s: &Value| {
            q.is_empty()
                || clean(&s["label"]).to_lowercase().contains(&q)
                || clean(&s["address"]).to_lowercase().contains(&q)
        };
        self.visible = self
            .servers
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                matches(s) || s["tools"].as_array().into_iter().flatten().any(&matches)
            })
            .map(|(i, _)| i)
            .collect();
        self.selected = self
            .visible
            .iter()
            .position(|i| self.servers[*i]["address"] == previous)
            .unwrap_or(0);
        let server = self.server();
        let all = matches(server);
        self.tools = server["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, t)| all || matches(t))
            .map(|(i, _)| i)
            .collect();
        self.tool = self
            .tools
            .iter()
            .position(|i| self.server()["tools"][*i]["address"] == tool)
            .unwrap_or(0);
        self.in_tools &= !self.tools.is_empty();
    }
    pub fn update(&mut self, servers: Vec<Value>) {
        let addr = clean(&self.server()["address"]);
        let tool = clean(&self.current()["address"]);
        self.servers = servers;
        self.filter(&addr, &tool);
    }
    fn submit(&mut self, engine: &Backend, op: &'static str, args: Value, msg: &mut String) {
        if self.busy {
            *msg = "Waiting for the previous action".into();
            return;
        }
        self.busy = true;
        *msg = "Waiting for the gateway…".into();
        let tx = self.tx.clone();
        let gateway = engine.clone();
        tokio::spawn(async move {
            let result = match gateway.manage(op, args).await {
                Ok(data) => match op {
                    "refresh" => format!("Discovered {} tools", data["toolCount"]),
                    "access" => format!("Access saved · {}", policy(&data["action"])),
                    "auth/cancel" => "Sign-in cancelled".into(),
                    _ if data["pendingUntil"].is_string() => {
                        "Continue in the provider window".into()
                    }
                    _ => "Connection updated".into(),
                },
                Err(err) => format!("Failed · {}", err.replace('_', " ")),
            };
            let _ = tx.send(result).await;
        });
    }
    pub async fn handle(
        &mut self,
        key: KeyEvent,
        engine: &Backend,
        paired: bool,
        msg: &mut String,
    ) -> bool {
        if let Some((_, scroll)) = &mut self.details {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *scroll = scroll.saturating_add(1),
                _ => self.details = None,
            }
            return true;
        }
        if let Some((target, expected, mut selected)) = self.access.take() {
            match key.code {
                KeyCode::Esc => {
                    *msg = "Access unchanged".into();
                    return true;
                }
                KeyCode::Up | KeyCode::Char('k') => selected = selected.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => selected = (selected + 1).min(3),
                KeyCode::Char(n @ '1'..='4') => selected = (n as usize) - ('1' as usize),
                KeyCode::Enter => {
                    let action = MODES[selected].0;
                    self.submit(
                        engine,
                        "access",
                        json!({"target":target,"expected":expected,"action":action}),
                        msg,
                    );
                    return true;
                }
                _ => {}
            }
            self.access = Some((target, expected, selected));
            return true;
        }
        if self.editing {
            match key.code {
                KeyCode::Esc => {
                    self.editing = false;
                    self.search.clear()
                }
                KeyCode::Enter => {
                    self.editing = false;
                    return true;
                }
                KeyCode::Backspace => self.search.backspace(),
                KeyCode::Delete => self.search.delete(),
                KeyCode::Left => self.search.move_left(),
                KeyCode::Right => self.search.move_right(),
                KeyCode::Home => self.search.move_home(),
                KeyCode::End => self.search.move_end(),
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.search.clear()
                }
                KeyCode::Char(c) => self.search.insert_char(c),
                _ => return true,
            }
            self.filter("", "");
            return true;
        }
        let address = clean(&self.server()["address"]);
        match key.code {
            KeyCode::Char('/') => self.editing = true,
            KeyCode::Esc if !self.search.text.is_empty() => {
                self.search.clear();
                self.filter(&address, "");
            }
            KeyCode::Left | KeyCode::Esc | KeyCode::Char('h') => self.in_tools = false,
            KeyCode::Right | KeyCode::Enter | KeyCode::Char('l') if !self.in_tools => {
                self.in_tools = !self.tools.is_empty()
            }
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::Char('k' | 'j')
            | KeyCode::PageUp
            | KeyCode::PageDown => {
                let up = matches!(key.code, KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp);
                let delta = if matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) {
                    8
                } else {
                    1
                };
                let advance = |i: usize, n: usize| {
                    if up {
                        i.saturating_sub(delta)
                    } else {
                        (i + delta).min(n.saturating_sub(1))
                    }
                };
                if self.in_tools {
                    self.tool = advance(self.tool, self.tools.len())
                } else {
                    self.selected = advance(self.selected, self.visible.len());
                    self.filter(&clean(&self.server()["address"]), "");
                }
            }
            KeyCode::Enter if self.in_tools => {
                let path = clean(&self.current()["path"]);
                match engine.describe(path.clone()).await {
                    Ok(v) => {
                        let info = &v["items"][0];
                        let review = if self.current()["changed"] == true {
                            format!(
                                "\nBefore: {}\nAfter: {}",
                                self.current()["previous"],
                                self.current()["current"]
                            )
                        } else {
                            String::new()
                        };
                        self.details = Some((
                            format!(
                                "{path}\n\n{}\n\n{}\n\nAccess · {}{review}",
                                clean(&info["signature"]),
                                clean(&info["description"]),
                                policy(&self.current()["policy"])
                            ),
                            0,
                        ));
                    }
                    Err(err) => *msg = err,
                }
            }
            KeyCode::Char('p' | 'f') if paired => {
                *msg = "Access is read only. Request changes in the console.".into();
            }
            KeyCode::Char('p') if !self.current().is_null() => {
                let item = self.current();
                let selected = MODES
                    .iter()
                    .position(|(k, _)| item["override"] == *k)
                    .unwrap_or(3);
                self.access = Some((clean(&item["address"]), item["override"].clone(), selected));
            }
            KeyCode::Char('f') if !address.is_empty() => {
                self.submit(engine, "refresh", json!({"address":address}), msg)
            }
            KeyCode::Char('a' | 'b' | 'x') if !address.is_empty() => {
                if self.server()["auth"]["canRefresh"] != true {
                    *msg = "This connection has no renewal method".into();
                } else if key.code == KeyCode::Char('x') {
                    self.submit(engine, "auth/cancel", json!({"address":address}), msg)
                } else {
                    let mode = if key.code == KeyCode::Char('b') {
                        "browser"
                    } else {
                        "auto"
                    };
                    self.submit(
                        engine,
                        "auth/refresh",
                        json!({"address":address,"mode":mode}),
                        msg,
                    )
                }
            }
            _ => return false,
        }
        true
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect, remote: bool, paired: bool) {
        let [query, body, hint] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .areas(area);
        let value = if self.search.text.is_empty() && !self.editing {
            "Search connections and tools"
        } else {
            &self.search.text
        };
        let scroll = self
            .search
            .cursor_display_width()
            .saturating_sub(query.width.saturating_sub(6));
        frame.render_widget(
            Paragraph::new(format!(" /  {value}"))
                .scroll((0, scroll))
                .style(Style::default().fg(if self.editing {
                    Color::LightCyan
                } else {
                    Color::Gray
                })),
            query,
        );
        if self.editing && query.width > 5 {
            frame.set_cursor_position((
                query.x + 4 + self.search.cursor_display_width().saturating_sub(scroll),
                query.y,
            ));
        }
        let narrow = body.width < 75;
        let [left, right] = if narrow {
            if self.in_tools {
                [Rect::default(), body]
            } else {
                [body, Rect::default()]
            }
        } else {
            Layout::horizontal([
                Constraint::Length((body.width / 3).min(36)),
                Constraint::Fill(1),
            ])
            .areas(body)
        };
        if left.width > 0 {
            let items = self
                .visible
                .iter()
                .map(|idx| {
                    let s = &self.servers[*idx];
                    let warn = matches!(
                        s["auth"]["state"].as_str(),
                        Some("expired" | "failed" | "sign_in_required")
                    );
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            if warn { "! " } else { "  " },
                            Style::default().fg(Color::Yellow),
                        ),
                        Span::raw(clean(&s["label"])),
                        Span::styled(
                            format!("  {}", s["toolCount"]),
                            Style::default().fg(Color::DarkGray),
                        ),
                    ]))
                })
                .collect();
            draw_list(
                frame,
                left,
                items,
                self.selected,
                format!("Connections · {}", self.visible.len()),
                !self.in_tools,
            );
            if self.visible.is_empty() {
                frame.render_widget(
                    Paragraph::new(if self.servers.is_empty() {
                        "No saved connections. Press 1 to browse apps."
                    } else {
                        "No results. Esc to clear."
                    })
                    .wrap(Wrap { trim: true }),
                    left.inner(ratatui::layout::Margin {
                        horizontal: 2,
                        vertical: 2,
                    }),
                );
            }
        }
        if right.width > 0 && !self.server().is_null() {
            let s = self.server();
            let a = &s["auth"];
            let [summary, rows, detail] = Layout::vertical([
                Constraint::Length(if right.height > 13 { 6 } else { 3 }),
                Constraint::Min(3),
                Constraint::Length(if right.height > 13 { 2 } else { 1 }),
            ])
            .areas(right);
            let state = if a["canRefresh"] == true {
                clean(&a["state"]).replace('_', " ")
            } else {
                "No renewal available".into()
            };
            let mut lines = vec![
                Line::from(format!(
                    " {}  ·  {}",
                    clean(&s["transport"]).to_uppercase(),
                    state
                )),
                Line::from(format!(" Default access    {}", policy(&s["override"]))),
            ];
            if a["canRefresh"] == true {
                lines.push(
                    if a["lastRefreshedAt"].is_null() && a["lastVerifiedAt"].is_string() {
                        Line::from(format!(
                            " Last verified     {}",
                            timestamp(&a["lastVerifiedAt"])
                        ))
                    } else {
                        Line::from(format!(
                            " Last refreshed    {}",
                            timestamp(&a["lastRefreshedAt"])
                        ))
                    },
                );
                lines.push(if a["lastFailure"].is_string() {
                    Line::from(format!(
                        " Last attempt      {}",
                        clean(&a["lastFailure"]).replace('_', " ")
                    ))
                    .style(Style::default().fg(Color::Yellow))
                } else {
                    Line::from(format!(" Expires           {}", timestamp(&a["expiresAt"])))
                });
            }
            frame.render_widget(
                Paragraph::new(lines).block(frame_box(clean(&s["label"]), false)),
                summary,
            );
            let items = self
                .tools
                .iter()
                .map(|i| {
                    let t = &s["tools"][*i];
                    let color = match t["policy"].as_str() {
                        Some("ask") => Color::Yellow,
                        Some("block") => Color::LightRed,
                        _ => Color::LightGreen,
                    };
                    let mode = policy(&t["policy"]);
                    let label = clean(&t["name"]);
                    let width = rows.width.saturating_sub(23) as usize;
                    let mut left = String::new();
                    for g in label.graphemes(true) {
                        if left.width() + g.width() > width {
                            break;
                        }
                        left.push_str(g);
                    }
                    let padding = " ".repeat(width.saturating_sub(left.width()));
                    ListItem::new(Line::from(vec![
                        Span::raw(format!("{left}{padding} ")),
                        Span::styled(mode, Style::default().fg(color)),
                        Span::raw(if t["override"].is_null() { "" } else { " •" }),
                    ]))
                })
                .collect();
            draw_list(
                frame,
                rows,
                items,
                self.tool,
                format!("Tools · {}", self.tools.len()),
                self.in_tools,
            );
            let source = if self.current()["override"].is_string() {
                "Explicit rule"
            } else {
                "Inherited"
            };
            frame.render_widget(
                Paragraph::new(format!(
                    " {}   ·   {source}",
                    clean(&self.current()["address"])
                ))
                .wrap(Wrap { trim: true })
                .style(Style::default().fg(Color::Gray)),
                detail,
            );
        }
        let controls = if self.editing {
            " Enter apply  ·  Esc clear"
        } else if paired && self.server()["auth"]["canRefresh"] == true {
            " ← → pane   Enter inspect   / search   r reload\n a renew   b browser sign-in   x cancel"
        } else if paired {
            " ← → pane   Enter inspect   / search   r reload\n Access is read only"
        } else if remote {
            " ← → pane   Enter inspect   p access   / search   r reload\n f refresh tools   a renew   b browser sign-in   x cancel"
        } else {
            " ← → pane   ↑ ↓ select   p access   / search   r reload\n f refresh tools   ·   Start the gateway for sign-in"
        };
        frame.render_widget(
            Paragraph::new(controls).style(Style::default().fg(Color::Gray)),
            hint,
        );
        if let Some((body, scroll)) = &self.details {
            let modal = centered_rect(88, 20, area);
            frame.render_widget(Clear, modal);
            frame.render_widget(
                Paragraph::new(body.as_str())
                    .wrap(Wrap { trim: false })
                    .scroll((*scroll, 0))
                    .block(frame_box("Tool details   ↑ ↓ scroll   Esc close", true)),
                modal,
            );
        }
        if let Some((target, _, selected)) = &self.access {
            let modal = centered_rect(70, 11, area);
            frame.render_widget(Clear, modal);
            let mut content = vec![Line::from(format!(" {target}")), Line::raw("")];
            for (idx, (_, name)) in MODES.iter().enumerate() {
                content.push(Line::from(format!("   {}   {name}", idx + 1)).style(
                    if *selected == idx {
                        Style::default().bg(Color::LightCyan).fg(Color::Black)
                    } else {
                        Style::default()
                    },
                ));
            }
            content.push(Line::raw(""));
            content.push(Line::raw(" ↑ ↓ choose   Enter save   Esc cancel"));
            frame.render_widget(
                Paragraph::new(content).block(frame_box(
                    if self.in_tools {
                        "Tool access"
                    } else {
                        "Connection default · tool overrides remain"
                    },
                    true,
                )),
                modal,
            );
        }
    }
}
