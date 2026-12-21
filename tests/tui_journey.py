"""Real terminal journey for the synthetic profile created by gateway_e2e.py."""

import secrets
import subprocess
import time


def journey(binary, profile, cli, policy, require, output):
    sock = "link-e2e-" + secrets.token_hex(6)

    def tmux(*args, check=True):
        return subprocess.run(
            ["tmux", "-L", sock, "-f", "/dev/null", *args],
            check=check,
            capture_output=True,
            text=True,
            timeout=5,
        ).stdout

    def screen(needle, copies=1, min_width=0):
        for _ in range(80):
            actual = tmux("capture-pane", "-p")
            if (
                actual.count(needle) >= copies
                and max((len(line) for line in actual.splitlines()), default=0)
                >= min_width
            ):
                return actual
            time.sleep(0.05)
        raise RuntimeError(f"Expected {needle!r} in terminal\n{actual}")

    def keys(*seq):
        tmux("send-keys", *seq)

    try:
        tmux(
            "new-session",
            "-d",
            "-x",
            "114",
            "-y",
            "29",
            "-c",
            str(profile),
            str(binary),
            "--data-dir",
            str(profile),
            "tui",
        )
        screen("LINK")
        keys("1")
        screen("NEEDS ATTENTION")
        keys("2", "Enter")
        first = screen("Always run")
        require(
            "Test" in first and "ping" in first and "Connected" in first,
            "tui_shared_catalog",
        )
        if output:
            output.with_suffix(".terminal.txt").write_text(first)
        keys("5", "Enter")
        screen("Allow once")
        keys("x")
        screen("Decline this request?")
        keys("Right", "Enter")
        screen("Declined")
        keys("5")
        screen("No pending approvals")
        require(not cli("approvals", "list")["pending"], "tui_resolves_daemon_approval")
        keys("2", "C-f", "p", "i", "n", "g", "Enter", "Right", "Enter")
        require("ping" in screen("Tool details"), "tui_inspects_tool")
        keys("p")
        screen("Require approval")
        keys("3", "Enter")
        screen("Access saved · Blocked")
        require(
            policy()["ping"] == "block" and policy()["other"] == "approve",
            "tui_changes_only_selected_tool",
        )
        keys("p", "4", "Enter")
        screen("Access saved · Inherit")
        screen("Always run")
        require(policy()["ping"] == "approve", "tui_restores_inherited_access")
        keys("9", "e", "C-u")
        tmux("send-keys", "-l", 'return "é日本語')
        tmux("resize-window", "-x", "45", "-y", "15")
        for cluster in ["e\u0301", "👩🏽‍💻", "🇨🇦", "क्‍ष", "שׁ"]:
            tmux("send-keys", "-l", cluster)
            keys("BSpace")
        tmux("resize-window", "-x", "114", "-y", "29")
        tmux("send-keys", "-l", '界"')
        keys("Enter")
        screen("Execution completed")
        # tmux may still expose the compact frame before SIGWINCH is handled.
        actual = screen("é日本語界", copies=2, min_width=100)
        if output:
            output.with_suffix(".unicode.txt").write_text(actual)
        keys("Escape")
        require(actual.count("é日本語界") >= 2, "tui_unicode_roundtrip_after_resize")
        keys("q")
        for _ in range(60):
            if not tmux("list-sessions", check=False):
                break
            time.sleep(0.05)
        require(not tmux("list-sessions", check=False), "tui_clean_exit")
    finally:
        tmux("kill-server", check=False)
