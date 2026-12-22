//! Keyboard and mouse share one action dispatcher. Never let paste enter
//! the shortcut path, and never treat a new row index as a confirmed ID.
use super::*;
use connections::MODES;
use crossterm::event::{MouseButton, MouseEventKind};
use render::Screen;
use views::val;

fn edit(buf: &mut GraphemeInput, key: KeyEvent) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Home => buf.move_home(),
        KeyCode::End => buf.move_end(),
        KeyCode::Left => buf.move_left(),
        KeyCode::Right => buf.move_right(),
        KeyCode::Delete => buf.delete(),
        KeyCode::Backspace => buf.backspace(),
        KeyCode::Char('u') if ctrl => buf.clear(),
        KeyCode::Char(c)
            if !ctrl && !c.is_control() && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            buf.insert_char(c)
        }
        _ => return false,
    }
    true
}

impl TuiState {
    pub(super) fn editing(&self) -> bool {
        matches!(
            self.focus,
            FocusMode::PlaygroundInput | FocusMode::SearchInput
        ) || self.view.filtering
            || matches!(
                self.view.page,
                Page::Find | Page::Answer(_) | Page::Custom | Page::Entry(_)
            )
    }
    fn editor(&mut self) -> &mut GraphemeInput {
        match self.focus {
            FocusMode::PlaygroundInput => &mut self.playground,
            FocusMode::SearchInput => &mut self.search,
            _ => &mut self.view.query,
        }
    }
    fn move_by(&mut self, by: i32, n: usize) {
        if n > 0 {
            self.view.at = (self.view.at as i64 + i64::from(by)).rem_euclid(n as i64) as usize;
            self.view.scroll = None;
        }
    }
    fn scroll(&mut self, n: i32, screen: &Screen) {
        let next = screen.top.saturating_add_signed(n as isize).min(screen.max);
        if self.tab == Tab::Playground && self.view.page == Page::Main {
            self.playground_scroll = next.min(u16::MAX as usize) as u16;
        } else {
            self.view.scroll = Some(next);
        }
    }
    fn approval_action(&self, scope: &'static str) -> Option<Action> {
        let id = match &self.view.page {
            Page::Review(id) => id.clone(),
            Page::Main if self.tab == Tab::Approvals => {
                self.approvals.get(self.view.at)?.request_id.clone()
            }
            _ => return None,
        };
        if self.paired() {
            return Some(Action::Open(Page::Review(id)));
        }
        if self.request(&id)?.status == "input-required" && scope != "decline" {
            return Some(Action::Open(Page::Answer(id)));
        }
        Some(Action::Open(Page::Confirm(Decision::Review(id, scope))))
    }
    pub(super) fn input(&mut self, ev: Event, screen: &Screen) -> Result<Option<Action>, ()> {
        let n = screen.actions.len();
        let action = |i: usize| screen.actions.get(i).cloned();
        let code = match ev {
            Event::Mouse(m) => {
                let a = match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => screen.click(m.column, m.row),
                    MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                        let by = if m.kind == MouseEventKind::ScrollDown {
                            1
                        } else {
                            -1
                        };
                        if n > 1 && !screen.horizontal {
                            self.move_by(by, n);
                        } else {
                            self.scroll(by * 3, screen);
                        }
                        None
                    }
                    _ => None,
                };
                if let Some(Action::Select(i)) = a {
                    self.view.at = i;
                    return Ok(action(i));
                }
                return Ok(a);
            }
            Event::Paste(text) if self.editing() => {
                if self.editor().text.len() + text.len() > 65536 {
                    self.status_msg = "Paste is too large. Limit input to 64 KiB.".into();
                    return Ok(None);
                }
                if self.focus == FocusMode::PlaygroundInput {
                    self.playground.insert_str(&text);
                } else if !text.chars().any(char::is_control) {
                    self.editor().insert_str(&text);
                } else {
                    self.status_msg = "Paste one line without control characters.".into();
                    return Ok(None);
                }
                self.view.at = 0;
                self.view.scroll = None;
                return Ok((self.focus == FocusMode::SearchInput).then_some(Action::AppMove(0)));
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
                    return Err(());
                }
                if self.editing() {
                    if self.view.page == Page::Entry("pair")
                        && self.view.info["field"] == "url"
                        && k.code == KeyCode::Char('t')
                        && k.modifiers.contains(KeyModifiers::CONTROL)
                    {
                        self.view.info["customCA"] = json!(self.view.info["customCA"] != true);
                        return Ok(None);
                    }
                    if k.code == KeyCode::Esc {
                        return Ok(Some(Action::Back));
                    }
                    if k.code == KeyCode::Enter {
                        return Ok(Some(match self.focus {
                            FocusMode::PlaygroundInput => Action::Execute,
                            FocusMode::SearchInput => Action::Filter,
                            _ if self.view.filtering => Action::Filter,
                            _ => action(self.view.at).unwrap_or(Action::Back),
                        }));
                    }
                    if self.focus == FocusMode::PlaygroundInput
                        && k.code == KeyCode::Char('r')
                        && k.modifiers.contains(KeyModifiers::CONTROL)
                    {
                        return Ok(Some(Action::Execute));
                    }
                    if edit(self.editor(), k) {
                        self.status_msg.clear();
                        self.view.at = 0;
                        self.view.scroll = None;
                        return Ok(
                            (self.focus == FocusMode::SearchInput).then_some(Action::AppMove(0))
                        );
                    }
                    if self.view.page != Page::Find
                        || !matches!(
                            k.code,
                            KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::BackTab
                        )
                    {
                        return Ok(None);
                    }
                }
                if k.modifiers.contains(KeyModifiers::CONTROL) {
                    return Ok(match k.code {
                        KeyCode::Char('r') if self.tab == Tab::Playground => Some(Action::Execute),
                        KeyCode::Char('f') => Some(Action::Filter),
                        _ => None,
                    });
                }
                k.code
            }
            _ => return Ok(None),
        };
        if self.delete.is_some() {
            match code {
                KeyCode::Char('n' | 'N') | KeyCode::Esc => return Ok(Some(Action::Back)),
                KeyCode::Char('y' | 'Y') => return Ok(Some(Action::Apply)),
                KeyCode::Enter => return Ok(action(self.view.at)),
                KeyCode::Left | KeyCode::BackTab => self.move_by(-1, n),
                KeyCode::Right | KeyCode::Tab => self.move_by(1, n),
                _ => {}
            }
            return Ok(None);
        }
        let main = self.view.page == Page::Main;
        if matches!(self.view.page, Page::Policy(..))
            && let KeyCode::Char(key @ '1'..='4') = code
        {
            self.view.at = key as usize - '1' as usize;
            return Ok(None);
        }
        let app = main && self.tab == Tab::Apps;
        let js = main && self.tab == Tab::Playground;
        let svc = main && self.tab == Tab::Connections
            || matches!(
                self.view.page,
                Page::Service(_) | Page::Tool(_) | Page::SignIn(_)
            );
        let review =
            main && self.tab == Tab::Approvals || matches!(self.view.page, Page::Review(_));
        let result = match code {
            KeyCode::Char('q') => return Err(()),
            KeyCode::Esc => Some(Action::Back),
            KeyCode::Char('m') => Some(Action::Open(Page::Menu)),
            KeyCode::Char('t') => Some(Action::Theme),
            KeyCode::Char('i') => Some(Action::Icons),
            KeyCode::Char('+') if self.tab == Tab::Connections => Some(Action::Open(Page::Setup)),
            KeyCode::Char('+') if self.tab == Tab::Agents => {
                Some(Action::Library("guides", Value::Null))
            }
            KeyCode::Char('+') if self.tab == Tab::Skills => {
                Some(Action::Library("new-skill", Value::Null))
            }
            KeyCode::Char('o') if svc && !self.paired() && !self.detached => self
                .selection()
                .filter(|(s, _)| s["generation"].is_i64())
                .map(|(s, _)| Action::Library("icon", s["address"].clone())),
            KeyCode::Char('a') if svc => self.selection().map(|(s, _)| {
                if connections::paused(s) {
                    Action::Open(Page::SignIn(val(s, "address").into()))
                } else {
                    Action::Library("probe", s["address"].clone())
                }
            }),
            KeyCode::Char('g') => Some(Action::Open(Page::Workspaces)),
            KeyCode::Char('?') => Some(Action::Open(Page::Help)),
            KeyCode::Char('/') => Some(Action::Open(Page::Find)),
            KeyCode::Char('r') => Some(Action::Reload),
            KeyCode::Char(key @ '0'..='9') => {
                Some(Action::Go(Tab::ALL[(key as usize - '0' as usize + 9) % 10]))
            }
            KeyCode::Char('d') if main && matches!(self.tab, Tab::Accounts | Tab::Apps) => {
                Some(Action::Remove)
            }
            KeyCode::Char('e') | KeyCode::Enter if js => Some(Action::Edit),
            KeyCode::Char('x') if js => Some(Action::Execute),
            KeyCode::Char('[') if app => Some(Action::ToolMove(-1)),
            KeyCode::Char(']') if app => Some(Action::ToolMove(1)),
            KeyCode::Enter if app => Some(Action::LoadTool(self.selected_tool)),
            KeyCode::Char('s') if app => Some(Action::Filter),
            KeyCode::Char('p') if svc => Some(Action::Access),
            KeyCode::Char(key @ ('f' | 'u' | 'b' | 'x')) if svc => {
                self.selection().map(|(service, _)| {
                    Action::Manage(
                        val(service, "address").into(),
                        match key {
                            'f' => "refresh",
                            'u' => "auto",
                            'b' => "browser",
                            _ => "cancel",
                        },
                    )
                })
            }
            KeyCode::Char('c') if review && !self.paired() => {
                Some(Action::Open(Page::Confirm(Decision::Clear)))
            }
            KeyCode::Char(mode @ ('a' | 's' | 'w' | 'x')) if review => {
                self.approval_action(match mode {
                    's' => "session",
                    'w' => "always",
                    'x' => "decline",
                    _ => "once",
                })
            }
            KeyCode::Enter if screen.reveal => Some(Action::ReadMore),
            KeyCode::Enter => action(self.view.at),
            KeyCode::Left | KeyCode::Char('h') if !screen.horizontal && !main => Some(Action::Back),
            KeyCode::Right | KeyCode::Char('l') if svc && !screen.horizontal => {
                action(self.view.at)
            }
            KeyCode::Home | KeyCode::End => {
                let end = code == KeyCode::End;
                if app {
                    return Ok(Some(Action::AppMove(if end { i32::MAX } else { i32::MIN })));
                } else if js || screen.horizontal || n == 0 {
                    self.scroll(if end { i32::MAX } else { i32::MIN }, screen)
                } else {
                    self.view.at = if end { n.saturating_sub(1) } else { 0 };
                    self.view.scroll = None;
                }
                None
            }
            KeyCode::PageUp | KeyCode::PageDown => {
                let sign = if code == KeyCode::PageUp { -1 } else { 1 };
                if n > 1 && !screen.horizontal && !app {
                    self.view.at = self.view.at.saturating_add_signed(sign * 8).min(n - 1);
                    self.view.scroll = None;
                } else {
                    self.scroll(sign as i32 * (screen.height as i32 - 2).max(1), screen);
                }
                None
            }
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('j' | 'k' | 'h' | 'l')
            | KeyCode::Tab
            | KeyCode::BackTab => {
                let up = matches!(
                    code,
                    KeyCode::Up | KeyCode::Left | KeyCode::Char('k' | 'h') | KeyCode::BackTab
                );
                let dir = if up { -1 } else { 1 };
                let vertical =
                    matches!(code, KeyCode::Up | KeyCode::Down | KeyCode::Char('j' | 'k'));
                if app {
                    return Ok(Some(if vertical {
                        Action::AppMove(dir)
                    } else {
                        Action::ToolMove(dir)
                    }));
                }
                if (screen.horizontal && vertical && screen.max > 0) || js || n == 0 {
                    self.scroll(dir, screen)
                } else {
                    self.move_by(dir, n)
                }
                None
            }
            _ => None,
        };
        Ok(result)
    }
}

pub(super) struct Session {
    pub state: TuiState,
    pub config: Config,
    pub engine: Backend,
    pub switched: bool,
    pub initial: Option<Backend>,
}

impl Session {
    pub(super) async fn process(
        &mut self,
        action: Action,
        screen: &Screen,
        terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
        input: &mut tokio::sync::mpsc::Receiver<io::Result<Event>>,
    ) -> Result<bool> {
        let title = match &action {
            Action::Setup(_) | Action::CustomNext => "Checking the service",
            Action::Connect => "Testing and connecting the client",
            Action::Save => "Saving connection",
            Action::Library("probe", _) => "Reading the provider tool list",
            Action::Execute => "Executing code",
            Action::Use(_) | Action::Visit(..) => "Opening workspace",
            Action::Apply | Action::Rule(_) => "Saving your decision",
            Action::Manage(_, _) => "Updating the connection",
            _ => "Reading from the gateway",
        };
        let can_cancel = !matches!(
            action,
            Action::Apply
                | Action::Rule(_)
                | Action::Connect
                | Action::Next
                | Action::Save
                | Action::Library("commit-skill" | "send-copy", _)
                | Action::Execute
                | Action::Manage(..)
        );
        let workspace = self.state.workspace().to_string();
        self.state.status_msg.clear();
        let mut quit_after = false;
        let outcome = {
            let task = self.dispatch(action, screen);
            tokio::pin!(task);
            let delay = tokio::time::sleep(Duration::from_millis(200));
            tokio::pin!(delay);
            let mut visible = false;
            loop {
                tokio::select! {
                    res=&mut task=>break res,
                    _=&mut delay, if !visible=>visible=true,
                    event=input.recv(), if visible=>{
                        match event.ok_or("Terminal closed")?.map_err(|e|e.to_string())? {
                            Event::Key(key) if key.kind==KeyEventKind::Press=>{
                                if key.code==KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL){
                                    if can_cancel{return Ok(true)}
                                    quit_after=true;
                                }else if can_cancel && key.code==KeyCode::Esc{
                                    break Err("Cancelled. No connection was saved.".to_owned())
                                }else {continue}
                            }
                            Event::Resize(_,_)=>{}
                            _=>continue,
                        }
                    }
                }
                terminal
                    .draw(|f| render::waiting(f, &workspace, title, can_cancel, quit_after))
                    .map_err(|e| e.to_string())?;
            }
        };
        if let Err(e) = outcome {
            self.state.status_msg = e;
        }
        Ok(quit_after)
    }
    async fn dispatch(&mut self, action: Action, screen: &Screen) -> Result<()> {
        let s = &mut self.state;
        let engine = &self.engine;
        let config = &self.config;
        match action {
            Action::Go(tab) => {
                if s.editing() {
                    s.focus = FocusMode::Normal;
                }
                s.home(tab);
                if tab == Tab::Apps {
                    s.refresh_selected_app_tools(engine).await;
                }
                if tab == Tab::Approvals
                    || tab == Tab::Activity
                    || tab == Tab::Agents
                    || tab == Tab::Skills
                {
                    s.sync(engine, config).await;
                }
            }
            Action::Library(op, value) => s.library_action(engine, config, op, value).await?,
            Action::Next => s.next_field(config, engine).await?,
            Action::Save => s.save_only(config, engine).await?,
            Action::Theme => {
                s.light = !s.light;
                crate::cli::clients::private_write(
                    &s.preference_path(config).with_extension("theme"),
                    if s.light { b"light" } else { b"dark" },
                )?;
            }
            Action::Icons => {
                s.graphics = !s.graphics;
                crate::cli::clients::private_write(
                    &s.preference_path(config).with_extension("icons"),
                    if s.graphics { b"on" } else { b"off" },
                )?;
                if s.graphics && !render::images_supported() {
                    s.status_msg =
                        "Text fallback · inline icons require a Kitty graphics terminal.".into();
                }
            }
            Action::Select(_) => {}
            Action::Scroll(by) => s.move_by(by, screen.actions.len()),
            Action::ReadMore => s.scroll((screen.height as i32 - 2).max(1), screen),
            Action::Open(p) => {
                if matches!(p, Page::Find | Page::Help | Page::Workspaces | Page::Menu)
                    && s.view.page == p
                {
                    s.back();
                    return Ok(());
                }
                let mut info = Value::Null;
                let mut idx = 0;
                match &p {
                    Page::Policy(_, expected) => {
                        if s.paired() {
                            return Err("Access is read only in a paired workspace.".into());
                        }
                        idx = MODES.iter().position(|(id, _)| expected == id).unwrap_or(3)
                    }
                    Page::Tool(path) => {
                        let data = engine.describe(path.clone()).await?;
                        if data["items"][0]["path"] != *path {
                            return Err("Tool no longer available. Press r to reload.".into());
                        }
                        info = data["items"][0].clone();
                    }
                    Page::Skill(key) => {
                        let skill = s
                            .skills
                            .iter()
                            .find(|v| v["key"] == *key)
                            .ok_or("Skill no longer available")?;
                        info = engine
                            .skills(json!({"key":key,"revision":skill["revision"]}))
                            .await?;
                    }
                    Page::Workspaces => match crate::cli::remotes::choices(config) {
                        Ok(list) => s.workspaces = list,
                        Err(e) => s.workspaces_error = Some(e),
                    },
                    Page::Setup => s.setup = setup::Wizard::default(),
                    Page::Custom => s.setup.slug.clear(),
                    Page::Confirm(Decision::Review(id, "input")) => {
                        let v: Value = serde_json::from_str(&s.view.query.text)
                            .map_err(|_| "Expected a JSON object.")?;
                        if !v.is_object() {
                            return Err("Expected a JSON object.".into());
                        }
                        let request = s.request(id).ok_or("Request no longer available.")?;
                        info = crate::schema::validate_and_apply_defaults(&request.schema, &v)
                            .map_err(|_| "Check the requested fields and their types.")?;
                    }
                    Page::Review(id) if s.request(id).is_none() => {
                        return Err("Request no longer available.".into());
                    }
                    _ => {}
                }
                let query = matches!(p, Page::Service(_)).then(|| s.view.query.clone());
                s.focus = FocusMode::Normal;
                s.open(p);
                s.view.info = info;
                s.view.at = idx;
                if let Some(input) = query {
                    s.view.query = input
                }
            }
            Action::Visit(name, page) => {
                if s.browsing().as_ref() != Some(&name) {
                    return Err("Choose the workspace again.".into());
                }
                let mut next = config.clone();
                let remote = crate::cli::remotes::resolve(&next, Some(&name))?
                    .ok_or("Pair the workspace again.")?;
                let known = &s.view.info["identity"];
                if known["workspace"] != remote.workspace
                    || known["profile"] != remote.profile
                    || known["deviceId"] != remote.device_id
                {
                    return Err("The workspace changed. Reload before opening.".into());
                }
                next.remote = Some(remote);
                let target = Backend::load(&next).await?;
                let mut state = TuiState::for_target(&next, &target);
                state.sync(&target, &next).await;
                if !state.online || state.identity != *known {
                    s.view.info = json!({"remote":name,"unavailable":true});
                    return Err("Work access changed. Reload the workspace.".into());
                }
                match &page {
                    Page::Service(id) if state.service(id).is_some() => {
                        state.open(page);
                    }
                    Page::Skill(key) => {
                        let skill = state
                            .skills
                            .iter()
                            .find(|v| v["key"] == *key)
                            .ok_or("Skill no longer available.")?;
                        let info = target
                            .skills(json!({"key":key,"revision":skill["revision"]}))
                            .await?;
                        state.home(Tab::Skills);
                        state.open(page);
                        state.view.info = info;
                    }
                    _ => return Err("This item changed. Reload the workspace.".into()),
                }
                self.switched = true;
                self.engine = target;
                self.config = next;
                self.state = state;
            }
            Action::Use(name) => {
                let mut next = config.clone();
                next.remote = crate::cli::remotes::resolve(&next, Some(&name))?;
                let target = if name == "local" && self.initial.is_some() {
                    self.initial.clone().unwrap()
                } else {
                    Backend::load(&next).await?
                };
                let mut state = TuiState::for_target(&next, &target);
                state.sync(&target, &next).await;
                self.switched = true;
                self.engine = target;
                self.config = next;
                self.state = state;
            }
            Action::Back => {
                if s.delete.take().is_some() {
                    s.focus = FocusMode::Normal;
                    s.status_msg = "Delete cancelled".into();
                    return Ok(());
                }
                if s.focus != FocusMode::Normal {
                    s.focus = FocusMode::Normal;
                    return Ok(());
                }
                if s.view.filtering
                    || !s.view.query.text.is_empty()
                        && matches!(s.view.page, Page::Service(_) | Page::Main)
                {
                    s.view.filtering = false;
                    s.view.query.clear();
                    s.view.at = 0;
                    s.view.scroll = None;
                    return Ok(());
                }
                if s.view.page == Page::Custom && !s.setup.slug.is_empty() {
                    s.view.query = GraphemeInput::new(std::mem::take(&mut s.setup.slug));
                    return Ok(());
                }
                s.back();
            }
            Action::Reload => {
                if !s.online && s.gateway && !s.paired() && !s.detached {
                    let url = crate::cli::daemon::read_service_url(config)
                        .ok_or("The local service is stopped. Run mlink service start.")?;
                    let next = Backend::remote(config, url.clone()).await?;
                    s.sync(&next, config).await;
                    if s.online {
                        s.origin = url;
                        self.engine = next;
                        self.switched = true;
                        self.initial = Some(self.engine.clone());
                        s.status_msg = "Reconnected to the local gateway".into();
                    }
                    return Ok(());
                }
                s.sync(engine, config).await;
                if s.online {
                    s.status_msg = "Reloaded".into();
                }
            }
            Action::Toggle => s.view.more = !s.view.more,
            Action::Technical => {
                let data = if s.technical {
                    b"off".as_slice()
                } else {
                    b"on".as_slice()
                };
                crate::cli::clients::private_write(&s.preference_path(config), data)?;
                s.technical = !s.technical;
            }
            Action::Filter => {
                if s.view.page == Page::Find {
                    s.view.query.clear();
                    s.view.at = 0;
                } else if s.tab == Tab::Apps && s.view.page == Page::Main {
                    s.focus = if s.focus == FocusMode::SearchInput {
                        FocusMode::Normal
                    } else {
                        FocusMode::SearchInput
                    };
                } else if matches!(s.view.page, Page::Service(_))
                    || s.view.page == Page::Main && matches!(s.tab, Tab::Skills | Tab::Connections)
                {
                    s.view.filtering = !s.view.filtering;
                    s.view.at = 0;
                    s.view.scroll = None;
                }
            }
            Action::Edit => {
                s.focus = FocusMode::PlaygroundInput;
                s.playground_scroll = 0;
            }
            Action::Execute => {
                let result = engine.mcp_execute(s.playground.text.clone()).await;
                s.playground_scroll = 0;
                match result {
                    Ok(v) => {
                        s.playground_output = serde_json::to_string_pretty(&v).unwrap_or_default();
                        s.sync(engine, config).await;
                        if s.online {
                            s.status_msg = match v["status"].as_str() {
                                Some("approval-required") => "Waiting for approval · Esc then 5",
                                Some("input-required") => "Input required · Esc then 5",
                                _ if v["execution"]["ok"] == false => "Execution failed",
                                _ => "Execution completed",
                            }
                            .into();
                        }
                    }
                    Err(err) => {
                        s.playground_output = format!("Error · {err}");
                        s.status_msg = "Execution failed".into();
                    }
                }
            }
            Action::SelectApp(i) => {
                s.selected_app = i;
                s.selected_tool = 0;
                s.view.scroll = None;
                s.focus = FocusMode::Normal;
                s.refresh_selected_app_tools(engine).await;
            }
            Action::AppMove(by) => {
                let n = s.apps.len().saturating_sub(1);
                s.selected_app = s.selected_app.saturating_add_signed(by as isize).min(n);
                s.selected_tool = 0;
                s.view.scroll = None;
                s.refresh_selected_app_tools(engine).await;
            }
            Action::ToolMove(by) => {
                s.selected_tool = s
                    .selected_tool
                    .saturating_add_signed(by as isize)
                    .min(s.selected_app_tools.len().saturating_sub(1));
                s.view.scroll = None;
            }
            Action::LoadTool(i) => {
                if let (Some(a), Some(t)) =
                    (s.apps.get(s.selected_app), s.selected_app_tools.get(i))
                {
                    let path = format!("tools.{}.{}", a.slug, t.name);
                    let keys = std::iter::once(a.slug.as_str()).chain(t.name.split('.'));
                    let expression = keys.fold(String::from("tools"), |mut v, k| {
                        if k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                            && !k.starts_with(|c: char| c.is_ascii_digit())
                        {
                            v.push('.');
                            v.push_str(k)
                        } else {
                            v.push_str(&format!("[{}]", json!(k)))
                        }
                        v
                    });
                    s.playground = GraphemeInput::new(format!("return await {expression}({{}})"));
                    s.home(Tab::Playground);
                    s.focus = FocusMode::PlaygroundInput;
                    s.playground_scroll = 0;
                    s.status_msg = format!("Loaded {path} into Execute");
                }
            }
            Action::Remove => s.begin_delete()?,
            Action::Apply => s.apply(engine, config).await?,
            Action::Access => {
                if s.paired() {
                    return Err("Access is read only. Request changes in the console.".into());
                }
                if let Some((service, item)) = s.selection() {
                    if service["capabilities"]["access"] != true {
                        return Err("This app manages its own policy.".into());
                    }
                    let id = val(item, "address").to_string();
                    let old = item["override"].clone();
                    s.open(Page::Policy(id, old.clone()));
                    s.view.at = MODES.iter().position(|(k, _)| old == *k).unwrap_or(3);
                }
            }
            Action::Rule(rule) => {
                if let Page::Policy(id, expected) = &s.view.page
                    && !s.paired()
                {
                    let value = engine
                        .manage(
                            "access",
                            json!({"target":id,"expected":expected,"action":rule}),
                        )
                        .await?;
                    s.back();
                    s.status_msg =
                        format!("Access saved · {}", connections::policy(&value["action"]));
                    s.sync(engine, config).await;
                }
            }
            Action::Manage(id, op) => s.manage(engine, config, id, op).await?,
            Action::Setup(choice) => s.choose(engine, choice).await?,
            Action::CustomNext => {
                let entry = &s.view.query.text;
                if s.setup.slug.is_empty() {
                    if !crate::ids::validate_slug(entry) {
                        return Err("Use 1–63 lowercase letters, hyphens or numbers.".into());
                    }
                    s.setup.slug = entry.clone();
                    s.view.query.clear();
                } else {
                    let choice = setup::custom(&s.setup.slug, entry)?;
                    s.choose(engine, choice).await?;
                }
            }
            Action::Agent(id) => s.prepare(config, id).await?,
            Action::Connect => {
                s.connect(config, engine).await?;
                s.sync(engine, config).await;
            }
        }
        Ok(())
    }
}

impl TuiState {
    fn begin_delete(&mut self) -> Result<()> {
        if self.paired() {
            return Err("This action requires the local operator.".into());
        }
        if self.tab == Tab::Apps {
            let app = self.apps.get(self.selected_app).ok_or("Select an app")?;
            if app.kind == "builtin" {
                return Err("The built-in Link app cannot be deleted.".into());
            }
            self.delete = Some((app.id.clone(), app.slug.clone()));
            self.focus = FocusMode::ConfirmDeleteApp;
        } else {
            let acc = match &self.view.page {
                Page::Account(id) => self.accounts.iter().find(|v| v["id"] == *id),
                _ => self.accounts.get(self.view.at),
            }
            .ok_or("Select a saved account.")?;
            self.delete = Some((val(acc, "id").into(), val(acc, "label").into()));
            self.focus = FocusMode::ConfirmDeleteAccount;
        }
        self.view.at = 0;
        Ok(())
    }
    pub(super) async fn apply(&mut self, engine: &Backend, config: &Config) -> Result<()> {
        if let Some((id, name)) = self.delete.take() {
            let app = self.focus == FocusMode::ConfirmDeleteApp;
            self.focus = FocusMode::Normal;
            if self.paired() {
                return Err("Deletion requires a local operator.".into());
            }
            if app {
                engine.delete_app(&id).await?;
            } else {
                engine.delete_account(&id).await?;
            }
            self.home(if app { Tab::Apps } else { Tab::Accounts });
            self.sync(engine, config).await;
            if self.online {
                self.status_msg = format!("Deleted {name}");
            }
            return Ok(());
        }
        let Page::Confirm(decision) = self.view.page.clone() else {
            return Ok(());
        };
        match decision {
            Decision::Review(id, mode) => {
                if self.paired() {
                    return Err("Review this request in a separate session.".into());
                }
                let p = self.request(&id).ok_or("Request no longer available.")?;
                let description = self.request_summary(p);
                let accept = mode != "decline";
                let response = ResumeResponse {
                    action: if accept {
                        "accept".into()
                    } else {
                        "decline".into()
                    },
                    content: match mode {
                        "input" => Some(self.view.info.clone()),
                        "decline" => None,
                        _ => Some(json!({})),
                    },
                };
                let scope = match mode {
                    "always" | "session" => mode,
                    _ => "once",
                };
                let request = engine.decide(&id, response, scope).await;
                self.home(Tab::Approvals);
                self.sync(engine, config).await;
                let result = request?;
                if matches!(val(&result, "status"), "unavailable" | "busy") {
                    return Err("Request no longer available. Check the latest approvals.".into());
                }
                let label = match mode {
                    "decline" => "Declined",
                    "input" => "Answer submitted",
                    "session" => "Approved for session",
                    "always" => "Approved for this deployment",
                    _ => "Approved once",
                };
                let failed = accept
                    && (result["execution"]["ok"] == false
                        || result["execution"]["value"]["value"]["error"].is_object());
                if failed {
                    self.note("Tool failed after approval", description);
                    return Err("The request failed. Inspect Activity before trying again.".into());
                }
                self.note(label, description);
                self.open(Page::Receipt);
            }
            Decision::Clear => {
                if self.paired() {
                    return Err("Clearing grants requires a local operator.".into());
                }
                let v = engine.clear_grants().await?;
                if views::rows(&v, "grants")
                    .iter()
                    .any(|g| g["scope"] == "session")
                {
                    return Err("Session grants remain. Reload and retry.".into());
                }
                self.back();
                self.status_msg = "Session approvals cleared".into();
            }
            Decision::Disconnect(agent) => {
                if !self.connected().any(|a| a["client"] == agent) {
                    return Err("Agent changed. Reload first.".into());
                }
                let profile = self.owned_profile(&agent).cloned();
                crate::cli::clients::terminal_plan(
                    config,
                    "disconnect",
                    Some(&agent),
                    None,
                    None,
                    false,
                )
                .await?;
                self.home(Tab::Agents);
                self.sync(engine, config).await;
                if let Some(p) = profile {
                    engine
                        .manage(
                            "profiles",
                            json!({"action":"delete","slug":p["slug"],"expected":p}),
                        )
                        .await?;
                }
                self.note(
                    format!("Disconnected {}", setup::label(&agent)),
                    "Managed entry removed.",
                );
                self.status_msg = "Agent disconnected".into();
            }
            Decision::Access {
                agent,
                grant,
                add,
                expected,
            } => {
                if self.paired() {
                    return Err("Access is read only.".into());
                }
                self.load_agents(config, engine).await;
                if self.owned_profile(&agent) != Some(&expected) {
                    return Err("Agent access changed. Reload before editing.".into());
                }
                let new = setup::profile_edit(engine, &expected, &grant, add).await?;
                self.back();
                if matches!(grant, Grant::Skill(_)) {
                    self.back();
                }
                self.sync(engine, config).await;
                if self.owned_profile(&agent) != Some(&new) {
                    return Err("Could not verify access. Reload before editing.".into());
                }
                self.note(
                    format!("Updated {} access", setup::label(&agent)),
                    if add {
                        "Granted access."
                    } else {
                        "Removed access."
                    },
                );
                self.status_msg = "Access saved".into();
            }
        }
        Ok(())
    }

    pub(super) async fn manage(
        &mut self,
        engine: &Backend,
        config: &Config,
        id: String,
        op: &str,
    ) -> Result<()> {
        let service = self.service(&id).ok_or("Select a connection.")?;
        let name = val(service, "label").to_string();
        let msg = if op == "refresh" {
            if self.paired() {
                return Err("Access is read only. Request changes in the console.".into());
            }
            let v = engine.manage("refresh", json!({"address":id})).await?;
            format!("Refreshed {name} · {} tools", v["toolCount"])
        } else {
            if service["auth"]["canRefresh"] != true {
                return Err("This connection has no renewal method.".into());
            }
            let cancel = op == "cancel";
            let v = if cancel {
                engine.manage("auth/cancel", json!({"address":id})).await?
            } else {
                engine
                    .manage("auth/refresh", json!({"address":id,"mode":op}))
                    .await?
            };
            if cancel {
                self.awaiting_sign_in = None;
                "Sign-in cancelled".into()
            } else if v["pendingUntil"].is_string() {
                self.awaiting_sign_in = Some(id.clone());
                "Continue in the provider window".into()
            } else if v["lastFailure"].is_string() {
                return Err("Sign-in failed. Review provider settings and retry.".into());
            } else {
                format!("Updated {name}")
            }
        };
        self.sync(engine, config).await;
        if self.online {
            if op != "refresh"
                && op != "cancel"
                && self
                    .service(&id)
                    .is_some_and(|s| s["auth"]["state"] == "connected")
            {
                self.note(format!("Reconnected {name}"), "Sign-in is current.");
                if matches!(self.view.page, Page::SignIn(_)) {
                    self.home(Tab::Home)
                }
                self.status_msg = format!("Updated {name}");
            } else {
                self.status_msg = msg;
            }
        }
        Ok(())
    }
}
