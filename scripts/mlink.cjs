#!/usr/bin/env node
// The package contains the same native binaries as the GitHub release archives.
const { spawnSync } = require("node:child_process");
const { join } = require("node:path");

const exe = join(__dirname, "native", process.platform + "-" + process.arch,
  process.platform === "win32" ? "mlink.exe" : "mlink");
const args = process.argv.slice(2);
const result = spawnSync(exe, args, { stdio: "inherit" });
if (result.error) {
  console.error("Cannot run mlink on " + process.platform + "-" + process.arch +
    ". Check the supported platforms and install the full @novnski/link package.");
  process.exitCode = 1;
} else if (result.signal) {
  process.kill(process.pid, result.signal);
} else {
  process.exitCode = result.status;
}
