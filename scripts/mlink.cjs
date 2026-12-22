#!/usr/bin/env node
// The package contains the same native binaries as the GitHub release archives.
const { spawn } = require("node:child_process");
const { join } = require("node:path");

const exe = join(__dirname, "native", process.platform + "-" + process.arch,
  process.platform === "win32" ? "mlink.exe" : "mlink");
const child = spawn(exe, process.argv.slice(2), { stdio: "inherit" });

// A terminal sends Ctrl+C to the whole foreground process group. Let mlink
// handle it once, but relay signals sent directly to the wrapper by a host.
const interrupt = () => {};
const terminate = () => child.kill("SIGTERM");
const hangup = () => child.kill("SIGHUP");
process.on("SIGINT", interrupt);
process.on("SIGTERM", terminate);
process.on("SIGHUP", hangup);

child.on("error", () => {
  console.error("Cannot run mlink on " + process.platform + "-" + process.arch +
    ". Check the supported platforms and install the full @novnski/link package.");
  process.exitCode = 1;
});
child.once("close", (code, signal) => {
  process.off("SIGINT", interrupt);
  process.off("SIGTERM", terminate);
  process.off("SIGHUP", hangup);
  if (signal) {
    process.kill(process.pid, signal);
  } else if (code >= 0) {
    process.exitCode = code;
  }
});
