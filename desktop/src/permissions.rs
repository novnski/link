//! Keep a stable target while editing. The server checks the previous value
//! at commit time so an older window cannot overwrite a newer decision.
use super::*;
use serde_json::json;

const OPTIONS: [(&str, &str, &str); 4] = [
    ("approve", "Always run", "Run immediately when requested."),
    ("ask", "Require approval", "Pause each call for a decision."),
    (
        "block",
        "Block",
        "Reject calls before contacting the provider.",
    ),
    (
        "inherit",
        "Inherit",
        "Remove this override and follow the underlying rule.",
    ),
];
pub fn policy(value: &Value) -> &'static str {
    OPTIONS
        .iter()
        .find(|(key, _, _)| value == key)
        .map(|(_, label, _)| *label)
        .unwrap_or("Inherit")
}
pub struct Editor {
    target: String,
    expected: Value,
    choice: usize,
    tool: bool,
    inherited: Value,
}
impl Panel {
    pub fn discover(&mut self) {
        if !self.online || self.busy.is_some() || self.editor.is_some() {
            return;
        }
        let Some(s) = self.server() else { return };
        let address = text(s, "address");
        self.message = format!("Refreshing tools for {}…", text(s, "label"));
        self.busy = Some("#discovery".into());
        gateway::manage(self.tx.clone(), "refresh", json!({"address":address}));
    }
    pub fn open_editor(&mut self, row: Option<usize>) {
        if !self.online || self.busy.is_some() || self.editor.is_some() {
            return;
        }
        let Some(s) = self.server() else { return };
        let item = if let Some(index) = row {
            let Some(i) = self.tool_rows.get(index) else {
                return;
            };
            &s["tools"][*i]
        } else {
            s
        };
        let target = text(item, "address");
        if target.is_empty() {
            return;
        }
        let expected = item["override"].clone();
        let choice = OPTIONS
            .iter()
            .position(|(key, _, _)| expected == *key)
            .unwrap_or(3);
        self.editor = Some(Editor {
            target,
            expected,
            choice,
            tool: row.is_some(),
            inherited: item["inherited"].clone(),
        });
        self.searching = false;
        self.in_tools = row.is_some();
        if let Some(i) = row {
            if self.tool != i {
                self.detail = None;
            }
            self.tool = i;
        }
    }
    pub fn editor_key(&mut self, key: &str) {
        let Some(edit) = self.editor.as_mut() else {
            return;
        };
        match key {
            "escape" => self.editor = None,
            "up" => edit.choice = edit.choice.saturating_sub(1),
            "down" | "tab" => edit.choice = (edit.choice + 1) % 4,
            "1" | "2" | "3" | "4" => edit.choice = usize::from(key.as_bytes()[0] - b'1'),
            "enter" | "return" => self.save_access(),
            _ => {}
        }
    }
    fn save_access(&mut self) {
        let Some(edit) = self.editor.take() else {
            return;
        };
        if !self.online || self.busy.is_some() {
            return;
        }
        let action = OPTIONS[edit.choice].0;
        if edit.expected == action || (action == "inherit" && edit.expected.is_null()) {
            self.message = "Access unchanged".into();
            return;
        }
        self.message = "Saving access…".into();
        self.busy = Some("#access".into());
        gateway::manage(
            self.tx.clone(),
            "access",
            json!({"target":edit.target,"action":action,"expected":edit.expected}),
        );
    }
}
impl Editor {
    pub fn view(&self, cx: &mut Context<Panel>) -> gpui::AnyElement {
        let choices = OPTIONS
            .iter()
            .enumerate()
            .map(|(i, (_, name, explanation))| {
                let on = i == self.choice;
                let explanation = if i == 3 && self.tool {
                    format!("Use the connection rule · {}", policy(&self.inherited))
                } else {
                    explanation.to_string()
                };
                div()
                    .id(("choice", i))
                    .role(Role::Button)
                    .aria_label(*name)
                    .cursor_pointer()
                    .rounded_md()
                    .px_3()
                    .py_2()
                    .border_1()
                    .border_color(rgb(if on { ACCENT } else { LINE }))
                    .bg(rgb(if on { PICK } else { BG }))
                    .hover(move |d| d.bg(rgb(if on { PICK } else { HOVER })))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(14.))
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(if on { ACCENT } else { QUIET }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(on, |d| {
                                d.child(div().size(px(8.)).rounded_full().bg(rgb(ACCENT)))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                label(*name, if on { ACCENT } else { TXT }, 13.)
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(label(explanation, DIM, 12.)),
                    )
                    .child(meta((i + 1).to_string()))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(edit) = &mut s.editor {
                            edit.choice = i;
                        }
                        cx.notify()
                    }))
            });
        let title = if self.tool {
            "Tool access"
        } else {
            "Connection default"
        };
        div()
            .id("access_modal")
            .role(Role::Dialog)
            .aria_label(title)
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .bg(gpui::rgba(0x06080dbc))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(476.))
                    .p_5()
                    .gap_2()
                    .rounded_xl()
                    .border_1()
                    .border_color(rgb(0x404959))
                    .bg(rgb(0x1c2028))
                    .shadow_lg()
                    .child(label(title, TXT, 19.).font_weight(FontWeight::SEMIBOLD))
                    .child(
                        label(self.target.clone(), ACCENT, 12.)
                            .font_family("Menlo")
                            .truncate(),
                    )
                    .child(
                        label(
                            if self.tool {
                                "This rule affects one tool."
                            } else {
                                "Applies to current and future tools without a tool override."
                            },
                            DIM,
                            12.,
                        )
                        .mb_1(),
                    )
                    .children(choices)
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .mt_2()
                            .items_center()
                            .child(label("↑ ↓  Choose     Esc  Cancel", QUIET, 12.).flex_1())
                            .child(
                                button("cancel_policy", "Cancel", false).on_click(cx.listener(
                                    |s, _, _, cx| {
                                        s.editor = None;
                                        cx.notify()
                                    },
                                )),
                            )
                            .child(button("save_policy", "Save access", true).on_click(
                                cx.listener(|s, _, _, cx| {
                                    s.save_access();
                                    cx.notify()
                                }),
                            )),
                    ),
            )
            .into_any_element()
    }
}
