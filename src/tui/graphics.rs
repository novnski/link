//! The Kitty graphics protocol is optional. Only bundled fixed PNGs are
//! emitted, never untrusted URLs, filenames, or bytes from MCP metadata.
use serde_json::Value;
use std::{
    io::{self, Write},
    sync::LazyLock,
};

static MARKS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../library/art/terminal.json"))
        .expect("bundled service images")
});
pub fn supported() -> bool {
    let var = |k| std::env::var(k).unwrap_or_default();
    let term = var("TERM");
    var("NO_COLOR").is_empty()
        && var("TMUX").is_empty()
        && var("STY").is_empty()
        && (term == "xterm-kitty" || term == "xterm-ghostty" || var("LINK_TUI_ICONS") == "kitty")
}
pub(crate) type Image = (String, usize, usize);
#[derive(Default)]
pub(super) struct Layer {
    offset: u32,
    visible: Vec<Image>,
}
impl Layer {
    pub fn paint(&mut self, next: &[Image]) -> io::Result<()> {
        if self.visible == next {
            return Ok(());
        }
        if self.offset == 0 {
            self.offset = rand::random_range(1..u32::MAX - 65536)
        }
        let mut tty = io::stdout().lock();
        for i in 0..self.visible.len() {
            write!(tty, "\x1b_Ga=d,d=I,i={},q=2\x1b\\", self.offset + i as u32)?;
        }
        self.visible.clear();
        if !next.is_empty() {
            write!(tty, "\x1b7")?;
            for (i, (id, x, y)) in next.iter().enumerate() {
                let Some(raw) = MARKS[id].as_str() else {
                    continue;
                };
                let mut chunks = raw.as_bytes().chunks(4096).peekable();
                write!(tty, "\x1b[{};{}H", y + 1, x + 1)?;
                let mut prefix = format!(
                    "a=T,f=100,t=d,i={},c=2,r=1,C=1,q=2,",
                    self.offset + i as u32
                );
                while let Some(bytes) = chunks.next() {
                    write!(
                        tty,
                        "\x1b_G{prefix}m={};",
                        u8::from(chunks.peek().is_some())
                    )?;
                    tty.write_all(bytes)?;
                    tty.write_all(b"\x1b\\")?;
                    prefix.clear()
                }
            }
            write!(tty, "\x1b8")?;
        }
        self.visible.extend_from_slice(next);
        tty.flush()
    }
}
impl Drop for Layer {
    fn drop(&mut self) {
        let _ = self.paint(&[]);
    }
}
