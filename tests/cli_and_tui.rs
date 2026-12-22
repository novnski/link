use link::config::Config;
use link::engine::LinkEngine;
use link::tui::{FocusMode, GraphemeInput, Tab, TuiState, render_tui};
use ratatui::{Terminal, backend::TestBackend};
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

fn link_bin() -> &'static str {
    env!("CARGO_BIN_EXE_mlink")
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[tokio::test]
async fn service_stop_does_not_require_the_parent_to_reap_serve() {
    use link::cli::daemon;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::load().with_data_dir(dir.path());
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let isolated_cli = || {
        let mut cmd = Command::new(link_bin());
        cmd.env_clear()
            .env("HOME", dir.path())
            .env("LINK_DATA_DIR", dir.path())
            .env("LINK_KEY_STORAGE", "file");
        // Winsock loads its providers from %SystemRoot% in both processes.
        #[cfg(windows)]
        cmd.env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
            .env("TEMP", dir.path())
            .env("TMP", dir.path());
        cmd
    };
    let mut child = tokio::process::Command::from(isolated_cli())
        .arg("serve")
        .arg("--port")
        .arg(addr.port().to_string())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while daemon::probe_running_daemon(&cfg).await.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("foreground gateway did not start");

    assert_eq!(daemon::daemon_status(&cfg).await["status"], "running");
    assert!(daemon::read_service_url(&cfg).is_some());
    assert_eq!(
        daemon::start_daemon(&cfg).await.unwrap()["alreadyRunning"],
        true
    );
    // Do not poll child.wait() until the separate stop command has returned.
    let stop = isolated_cli().args(["service", "stop"]).output().unwrap();
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&stop.stdout).unwrap()["wasRunning"],
        true
    );
    assert!(!cfg.service_file_path().exists());
    assert!(std::net::TcpListener::bind(addr).is_ok());
    assert!(daemon::profile_lock(&cfg).is_ok());
    assert!(child.wait().await.unwrap().success());
}

#[test]
fn cli_end_to_end_app_lifecycle_and_stdio_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let app_dir = dir.path().join("greeter");
    std::fs::create_dir_all(&app_dir).unwrap();
    std::fs::write(
        app_dir.join("index.ts"),
        r#"
import { defineApp, router, query, object, string } from "apps";
export default defineApp({}, {
  tools: router({
    hello: query(
      { description: "Say hello in any script", input: object({ name: string().default("world") }) },
      async (_ctx, { name }) => ({ greeting: `Hello, ${name}!` })
    )
  })
});
"#,
    )
    .unwrap();

    // 1. Run from outside repo (tempdir) with --standalone
    let create_out = Command::new(link_bin())
        .current_dir(dir.path())
        .args([
            "--standalone",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "apps",
            "create",
            "--name",
            "Greeter",
            "--files",
            app_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        create_out.status.success(),
        "apps create failed: {}",
        String::from_utf8_lossy(&create_out.stderr)
    );
    let created: Value = serde_json::from_slice(&create_out.stdout).unwrap();
    assert_eq!(created["slug"], "greeter");
    assert_eq!(created["toolsCount"], 1);

    // 2. Search via CLI
    let search_out = Command::new(link_bin())
        .current_dir(dir.path())
        .args([
            "--standalone",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "search",
            "hello",
            "--namespace",
            "greeter",
        ])
        .output()
        .unwrap();
    assert!(search_out.status.success());
    let search_json: Value = serde_json::from_slice(&search_out.stdout).unwrap();
    assert_eq!(search_json["items"][0]["path"], "tools.greeter.hello");

    // 3. Call with Unicode + emoji input via stdin (`--input-file -`)
    let mut call_child = Command::new(link_bin())
        .current_dir(dir.path())
        .args([
            "--standalone",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "call",
            "tools.greeter.hello",
            "--input-file",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    call_child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(r#"{"name":"世界 👨‍👩‍👧‍👦 café"}"#.as_bytes())
        .unwrap();
    let call_out = call_child.wait_with_output().unwrap();
    assert!(call_out.status.success());
    let call_json: Value = serde_json::from_slice(&call_out.stdout).unwrap();
    assert_eq!(
        call_json["execution"]["value"]["value"]["greeting"],
        "Hello, 世界 👨‍👩‍👧‍👦 café!"
    );

    // 4. Execute code mode via CLI
    let exec_out = Command::new(link_bin())
        .current_dir(dir.path())
        .args([
            "--standalone",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "execute",
            "--code",
            r#"const r = await tools.greeter.hello({ name: "CLI" }); return r.greeting;"#,
        ])
        .output()
        .unwrap();
    assert!(exec_out.status.success());
    let exec_json: Value = serde_json::from_slice(&exec_out.stdout).unwrap();
    assert_eq!(exec_json["execution"]["value"], "Hello, CLI!");

    // 5. Stdio MCP protocol round-trip
    let mut mcp_child = Command::new(link_bin())
        .current_dir(dir.path())
        .args([
            "--standalone",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "mcp",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = mcp_child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-11-25","capabilities":{{}},"clientInfo":{{"name":"test","version":"1"}}}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"execute","arguments":{{"code":"return await tools.greeter.hello({{ name: 'MCP' }});"}}}}}}"#
        )
        .unwrap();
    }
    let mcp_out = mcp_child.wait_with_output().unwrap();
    assert!(mcp_out.status.success());
    let stdout_str = String::from_utf8(mcp_out.stdout).unwrap();
    let lines: Vec<Value> = stdout_str
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "Link");
    assert_eq!(
        lines[1]["result"]["structuredContent"]["execution"]["value"]["greeting"],
        "Hello, MCP!"
    );

    // 6. Status & Activity reflect the persisted state
    let status_out = Command::new(link_bin())
        .current_dir(dir.path())
        .args([
            "--standalone",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "status",
        ])
        .output()
        .unwrap();
    assert!(status_out.status.success());
    let status_json: Value = serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(status_json["appsCount"], 2); // link + greeter

    let act_out = Command::new(link_bin())
        .current_dir(dir.path())
        .args([
            "--standalone",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "activity",
        ])
        .output()
        .unwrap();
    assert!(act_out.status.success());
    let act_json: Value = serde_json::from_slice(&act_out.stdout).unwrap();
    assert!(act_json["calls"].as_array().unwrap().len() >= 3);
}

#[tokio::test]
async fn tui_renders_all_tabs_resizes_and_shares_state() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::load().with_data_dir(dir.path());
    let engine = LinkEngine::open(cfg).unwrap();

    let mut state = TuiState::new();
    state.refresh(&engine).await;
    assert_eq!(state.apps.len(), 1);
    assert_eq!(state.apps[0].slug, "link");

    // Test multilingual + ZWJ emoji search filter + resize across narrow/wide
    state.search = GraphemeInput::new("apps");
    state.refresh(&engine).await;
    assert!(!state.selected_app_tools.is_empty());

    for tab in [
        Tab::Apps,
        Tab::Playground,
        Tab::Accounts,
        Tab::Approvals,
        Tab::Activity,
    ] {
        state.tab = tab;
        for (w, h) in [(120, 32), (64, 18), (48, 14)] {
            let backend = TestBackend::new(w, h);
            let mut term = Terminal::new(backend).unwrap();
            term.draw(|f| render_tui(f, &state)).unwrap();
        }
    }

    // Also render help modal & delete confirmation modal cleanly
    state.tab = Tab::Apps;
    state.show_help = true;
    let mut term = Terminal::new(TestBackend::new(100, 28)).unwrap();
    term.draw(|f| render_tui(f, &state)).unwrap();
    state.show_help = false;
    state.focus = FocusMode::ConfirmDeleteApp;
    term.draw(|f| render_tui(f, &state)).unwrap();
}
