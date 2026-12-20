//! A trusted, locally configured login that requires a real terminal.
//! The temporary launcher contains only the executable and rendezvous path.
//! Arguments and environment travel over a single private Unix socket.
use super::{Helper, sessions};
use std::{
    fs,
    io::{self, IsTerminal, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    process::Command,
};

struct Rendezvous(PathBuf);
impl Drop for Rendezvous {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("Link.command"));
        let _ = fs::remove_file(self.0.join("login.sock"));
        let _ = fs::remove_dir(&self.0);
    }
}
fn quote(s: &Path) -> io::Result<String> {
    let path = s.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    Ok(format!("'{}'", path.replace('\'', "'\\''")))
}
fn check_peer(pipe: &UnixStream) -> io::Result<()> {
    if pipe.peer_cred()?.uid() != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub async fn login(helper: &Helper) -> io::Result<bool> {
    let root =
        PathBuf::from("/tmp").join(format!("link-{}", hex::encode(rand::random::<[u8; 16]>())));
    fs::DirBuilder::new().mode(0o700).create(&root)?;
    let guard = Rendezvous(root);
    let script = guard.0.join("Link.command");
    let socket = guard.0.join("login.sock");
    let listener = UnixListener::bind(&socket)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&script)?;
    writeln!(
        file,
        "#!/bin/sh\nexec {} terminal-job {}",
        quote(&std::env::current_exe()?)?,
        quote(&socket)?
    )?;
    drop(file);
    let mut launcher = if let Some(program) =
        std::env::var_os("LINK_TERMINAL").filter(|s| Path::new(s).is_absolute())
    {
        Command::new(program)
    } else if cfg!(target_os = "macos") {
        let mut cmd = Command::new("/usr/bin/open");
        cmd.args(["-a", "Terminal"]);
        cmd
    } else {
        return Err(io::ErrorKind::Unsupported.into());
    };
    sessions::child_env(&mut launcher);
    let mut child = launcher
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let accepted = tokio::select! {
        conn=listener.accept()=>conn?,
        exit=child.wait()=>{
            if !exit?.success(){return Ok(false)}
            listener.accept().await?
        }
    };
    let mut stream = accepted.0;
    check_peer(&stream)?;
    drop(listener);
    drop(guard);
    let body = serde_json::to_vec(helper)?;
    stream
        .write_u32(
            body.len()
                .try_into()
                .map_err(|_| io::ErrorKind::InvalidInput)?,
        )
        .await?;
    stream.write_all(&body).await?;
    Ok(stream.read_u8().await? == 1)
}

/// Only invoked by the temporary launcher. Losing the gateway connection
/// cancels the child process, including when the user cancels from another UI.
pub async fn run(socket: PathBuf) -> io::Result<()> {
    if !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || socket.file_name().is_none_or(|name| name != "login.sock")
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut stream = UnixStream::connect(socket).await?;
    check_peer(&stream)?;
    let n = stream.read_u32().await? as usize;
    if n > 128 * 1024 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut body = vec![0u8; n];
    stream.read_exact(&mut body).await?;
    let h: Helper = serde_json::from_slice(&body)?;
    if !h.terminal || !Path::new(&h.program).is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut cmd = Command::new(h.program);
    sessions::child_env(&mut cmd);
    if let Some(term) = std::env::var_os("TERM") {
        cmd.env("TERM", term);
    }
    let mut child = cmd.args(h.args).envs(h.env).spawn()?;
    let success = tokio::select! {
        result=child.wait()=>result?.success(),
        _=stream.read_u8()=>{let _=child.kill().await;return Ok(())}
    };
    stream.write_u8(u8::from(success)).await?;
    Ok(())
}
