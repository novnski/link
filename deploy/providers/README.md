# Run one reviewed command provider

A command launched on the gateway reads files on that server. Keep laptop tools on a loopback-only Link profile and use the [combined client](../../docs/clients.md) when a task needs both. Gateways with a public origin or a non-loopback bind reject raw command imports, including saved commands from a personal profile. A workspace member cannot delegate a host command.

The optional companion supports Linux container images, one approved input file, zero network destinations and no credential forwarding. Link talks to a private Unix socket. Run the companion separately on the Docker host under operator control. Do not mount the Docker socket in Link or a provider. A missing companion, unsupported platform, changed input or mismatched manifest stops the request. The base image continues to support scripts and HTTP providers on its own.

## Prepare and approve

1. Use a trusted Unix host, Python 3.11 or later and a local Docker engine running Linux containers. This journey covers a native gateway with same-owner local sockets. The host running the companion must be trusted to manage Docker. Keep its runtime and socket directory outside the gateway data directory. Windows and runtimes that cannot enforce the flags below are unsupported.
2. Inspect and scan an image with an entrypoint that speaks line-delimited stdio MCP. Check its provenance, version, dependencies, built-in environment and absence of declared volumes. Review the exact local image ID from `docker image inspect --format '{{.Id}}' your-image` and keep the scan record. The `scan` field is an operator attestation. Link does not perform a third-party scan. Never include secrets in the image or approved file.
3. Set `LINK_PROVIDER_DIR` on the gateway to a private directory such as `/srv/link-providers`, mode 0700, owned by the service UID. Use a short absolute path that fits a Unix socket. Provision the gateway's profile and create the folder before starting the companion. Make a private, owner-only `reports.json` with mode 0600. Replace both placeholders with lowercase SHA-256 values. The input must be a canonical regular file up to 1 MiB, outside the gateway profile. Compute its digest with `shasum -a 256 /srv/reports/approved.txt`.

```json
{
  "transport": "stdio",
  "processScope": {
    "mode": "container",
    "package": "reports",
    "version": "1.0.0",
    "source": "internal/reports",
    "image": "sha256:REPLACE_WITH_IMAGE_ID",
    "scan": "passed",
    "readFile": "/srv/reports/approved.txt",
    "readSha256": "REPLACE_WITH_INPUT_DIGEST",
    "destinations": []
  }
}
```

4. Add the definition on the gateway host. No installation, pull, discovery or start happens here. Inspect the printed scope and resource limits before confirming the exact revision. Gateway identity, address, generation and saved configuration are bound together. The confirmation is a local operator action. Tool and account grants remain separate.

```sh
mlink connection add reports --file reports.json
mlink connection review reports
mlink connection review reports --confirm REVIEWED_REVISION
```

5. Start the companion from this directory, supervised by the operator. Substitute your actual profile directory. Stop with SIGTERM or Ctrl+C. Use the same slug for the socket basename and the connection.

```sh
python3 -I companion.py --manifest reports.json --profile /srv/link-data \
  --socket /srv/link-providers/reports.sock
```

6. From a separate terminal, run `mlink refresh reports`. Review the tools using `mlink access tools.reports.user.default`. Give a member only the necessary profile, app or tool and `account` grant for `saved/tools.reports.user.default`. Before approving a changed schema, inspect `mlink access tools.reports.user.default.read`. Connection edits retain explicit blocks. A changed version and a rollback each require `mlink connection edit reports --file reports.json`, fresh review, companion restart and discovery.

## Boundaries and removal

The companion accepts a matching manifest only. It copies the verified input into a private temporary directory and mounts only that snapshot at `/input/approved.txt`, read-only. A live process continues to see its approved snapshot. The next launch checks the source again. [Docker network isolation](https://docs.docker.com/engine/network/drivers/none/) leaves only loopback usable. The [runtime flags](https://docs.docker.com/reference/cli/docker/container/run/) enforce UID/GID 65532, a read-only root, no capabilities, no new privileges, 96 MiB, half a CPU, 24 processes and no automatic image pulls. The companion allows four concurrent sessions and limits each to five minutes. Link closes idle stdio sessions after ten seconds. A failed call, timeout or closed pipe tears down the whole provider container. An unknown result is never automatically replayed.

Run `mlink connection remove reports` to preview removal, then `mlink connection remove reports --confirm tools.reports.user.default`. Stop the companion. Verify `docker ps -a --filter label=link.provider=reports` and check that the private socket is gone. After an abrupt host or supervisor loss, inspect any remaining IDs and remove only verified instances of this provider before restarting. Remove the reviewed image and manifest when no longer needed. The original input file is operator-owned.

Run `python3 tests/restricted_provider_e2e.py target/debug/mlink target/restricted-provider-e2e.json` from the project root after a locked build to repeat the Linux container tests. It uses only synthetic files. The existing `tests/stdio_e2e.py` separately exercises personal host confinement.
