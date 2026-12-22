# One Linux host, one HTTPS endpoint

This setup runs the existing Link image as UID and GID 10001 behind Caddy. Only Caddy publishes a TCP port. The Link control plane is reachable from inside the gateway container. Do not publish 4312, attach unrelated workloads to this network or mount the Docker socket. Caddy's admin API and access logs are disabled. Proxy runtime logs are discarded to avoid recording browser capability URLs. The gateway uses bounded local logs.

## Prepare a new server

Use a Linux Docker Engine with Compose v2, local persistent storage supporting SQLite and file locks, and a DNS name you control. Point A and any AAAA records at the host, allow inbound TCP 443 and outbound DNS and HTTPS, and keep the certificate volume. Caddy can use the TLS-ALPN challenge on 443. The public template deliberately leaves port 80 closed. If your network terminates TLS elsewhere, use the [trusted proxy guide](../../docs/operations.md#serve-behind-a-tls-proxy) and validate the exact peer address. The supplied private network uses a fixed proxy IP. Choose an unused subnet on the host.

From the repository root, build a versioned image. The server needs no JavaScript runtime for Link apps and HTTP providers. Keep the previous image tag for rollback. Run the filesystem preparation below as the administrator responsible for this new host. Use an empty private directory outside the checkout and avoid terminal recording. The two key files must be independent, owned by 10001, mode 0600, and visible to the Docker daemon.

```sh
docker build -t link:your-tested-version .
cd deploy/compose
cp .env.example .env
umask 077
install -d -m 0700 /etc/link/secrets
openssl rand -hex 32 > /etc/link/secrets/owner.token
openssl rand -hex 32 > /etc/link/secrets/vault.key
chown 10001:10001 /etc/link/secrets/owner.token /etc/link/secrets/vault.key
openssl rand -hex 16
```

Set the last generated 32-digit **nonsecret** installation ID in `.env`. Keep that ID stable across restarts. Set the actual image tag, volume name, hostname and canonical HTTPS origin without a trailing slash. Never put the owner or vault keys in `.env`. Back them up independently. With file-backed Compose secrets the host file permissions matter. Use `LINK_TLS_POLICY=internal` only for private test certificates and explicitly trust only that test CA on test clients. For the public template keep the hostname, public URL and published port consistent.

```sh
docker compose config --quiet
docker compose run --rm --no-deps gateway installation init
docker compose up -d --wait
docker compose exec -T gateway mlink installation ready
```

Run initialization once. Startup refuses a missing volume, missing marker, mismatched ID, workspace, owner secret or encryption key. Never run initialization as a restart workaround. A second writer cannot acquire the service lock. Public `GET /health` exposes only a readiness word. The private probe also verifies the local installation, registered process and authenticated control endpoint.

## Enroll the first machine

The operator uses `docker compose exec -T gateway mlink` in a private shell. Use a reviewed, read-only HTTP MCP provider in this example. Configure authenticated providers using the [account and proposal guide](../../docs/operations.md#workspace-accounts-and-storage). Avoid putting headers or credentials in arguments.

```sh
docker compose exec -T gateway mlink apps import-mcp --name Docs --slug docs --url https://provider.example.com/mcp
docker compose exec -T gateway mlink profiles create reader --allow docs --read-only
docker compose exec -T gateway mlink workspace add reviewer
docker compose exec -T gateway mlink policy set member:reviewer app docs --effect allow
docker compose exec -T gateway mlink workspace invite reviewer --profile reader
```

Transfer only the one-time invitation through a protected channel. On the client pipe its raw value from a private input source to `mlink remote add shared https://gateway.example.com --device laptop`, then run `mlink remote test shared` and `mlink --remote shared search`. Grant standalone or app skills explicitly. Use `mlink --remote shared skills sync --dir "$HOME/.agents/skills" --dry-run` before installing. Use `mlink mcp --remote shared` for a stdio client. The HTTP interface accepts scoped devices at `/mcp` or `/mcp/reader`. Browsers use one-time login, provider consent and review routes. Member endpoints are scope-checked. Native provider OAuth callbacks and the client metadata document are reachable through HTTPS. Private app and account administration stay on the control plane. Do not assume a hosted client's OAuth support from a successful bearer-token test.

This shared gateway rejects raw stdio providers, even if the executable is installed in the gateway image. Use an HTTP provider or follow the [isolated provider guide](../providers/README.md) to run a reviewed container through the host companion. Keep the Docker socket outside the gateway. Changing the public hostname, callback path, provider registration, granted scopes or app deployment may require consent or a new approval.

## Keys, upgrades and recovery

For operator credential rotation stop the gateway and mount the previous protected token read-only at an extra path on a one-off container. Replace the owner file and run `installation rotate-control --previous /run/previous` with that extra mount. Remove it afterwards and recreate the container. Keep the vault key unchanged. Never rotate by deleting data.

Before upgrading, use a fresh, private transfer directory writable by UID 10001. Mount it only for the one-off commands. Protect the independent backup key and remove it from the transfer directory before transporting the archive.

```sh
docker compose run --rm --no-deps -v /private/transfer:/transfer gateway backup keygen --key-file /transfer/recovery.key
docker compose run --rm --no-deps -v /private/transfer:/transfer gateway backup create /transfer/current.mlb --key-file /transfer/recovery.key
docker compose run --rm --no-deps -v /private/transfer:/transfer gateway backup verify /transfer/current.mlb --key-file /transfer/recovery.key
docker compose stop gateway
```

Select the new immutable image in `.env`, run `docker compose up -d --wait`, check the private readiness probe, then repeat a scoped provider read, a skill read and a browser review. Revert the image tag if the existing schema remains compatible. Otherwise stop the writer and restore the pre-upgrade backup to a fresh volume. Never use `down -v` on a real installation.

For a planned second host stop the old service first and create a fresh archive with `--handoff`. Pin the new host to an empty volume, the original vault key and a fresh operator token. Set the installation ID in the new configuration. Transfer the verified archive and its key independently. The destination profile must not exist. **Skip initialization.**

```sh
docker compose run --rm --no-deps -v /private/transfer:/transfer gateway backup restore /transfer/move.mlb --key-file /transfer/recovery.key --to /data/profile
docker compose run --rm --no-deps gateway backup activate --confirm BACKUP_ID
docker compose run --rm --no-deps gateway installation adopt
docker compose up -d --wait
```

Reconcile permissions and re-pair each device. Follow [recovery and rollback](../../docs/operations.md#back-up-and-recover-an-installation) for source fencing, a retirement receipt and disaster recovery. Validate the new hostname and callbacks from the client before cutting DNS over. Retain the original volume offline until the replacement has passed the same checks.

## Repeat the deployment test

From a clean Linux checkout run `python3 tests/compose_e2e.py target/compose-e2e.json` after creating `target`. It builds the image and uses a private project, temporary secret files, random volume names, a loopback HTTPS port, a local test CA and a synthetic provider. It removes only its test resources at the end. CI uploads the JSON receipt. The test CA does not establish public DNS or certificate issuance.
