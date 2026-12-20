# Link for macOS

This GPUI application displays the local gateway's saved connections and tools. The gateway owns credentials, discovery, sessions and permissions. The window uses authenticated loopback requests and a revision notification to follow changes. Closing the last window exits the desktop process.

## Build and open

Use stable Rust, Xcode with its Metal toolchain, and macOS. Run these commands from the repository root.

```sh
cargo build --locked --release
./target/release/link service start
./desktop/build-macos.sh
open desktop/target/Link.app
```

The package is ad hoc signed for local use. To install it, copy `desktop/target/Link.app` into Applications. Run `link desktop` to reopen it. A custom local profile can be selected at launch with `LINK_DATA_DIR=/path/to/profile desktop/target/Link.app/Contents/MacOS/Link`.

## Work with a connection

- Press **⌘F** to search connection names and tool paths. Use **Tab** or **← / →** to switch panes and **↑ / ↓** to select. **Return** inspects a tool. **⌘C** copies the selected path.
- **Refresh tools** or **⇧⌘R** asks the selected provider to rediscover its tools. **⌘R** reloads the local snapshot.
- **Refresh token** tries renewal. **Sign in again** opens the provider flow on the gateway machine. During sign-in, choose **Cancel** to discard the pending attempt.
- Click a tool's access value or the connection default, or press **⌘P**. Choose an option with **1–4** and press **Return** to save. **Escape** discards the edit. An explicit tool setting wins over the connection default. **Inherit** removes that override.
- **⌘W** closes the window. The gateway keeps running.

The connection browser displays saved gateway profiles. Native app imports remain accessible from the CLI and the terminal's Apps tab. The desktop never opens the database directly.
