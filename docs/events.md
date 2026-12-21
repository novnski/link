# Trigger a workflow and deliver a scoped app event

The only new public surface is a registered `POST /hooks/APP/NAME`. It accepts signed JSON from a provider. It cannot administer the gateway or pick a workflow, account, tool, output field or destination. The private operator configures routes and subscribers with `mlink events --file -` using JSON on standard input, or through the authenticated local `/v1/events` endpoint. The gateway publishes signed HTTP messages. MCP resource and tool notifications stay separate. Link advertises no experimental MCP app-event capability.

## Configure a route

1. Configure a trusted HTTPS gateway, workspace, dedicated service account and [reviewed workflow](workflows.md). Set `LINK_EVENT_DESTINATIONS` to a comma-separated allowlist of exact HTTPS origins, including any non-default ports. The list is empty by default. Use no trailing slash. Existing outbound address checks also apply.
2. Generate independent random signing keys for the inbound provider and each subscriber. Use 24–64 random bytes per key, standard base64 encoded with a `whsec_` prefix. Share each secret only with its intended peer through a protected channel. Never include one in a URL, command-line argument or log. Enter the following document through the private CLI. Replace all uppercase placeholders before use.
3. The example assumes a workflow named `paid` on the `orders` app. It accepts exactly the scalar fields `order` and `total`. Its `verify` step keeps `state`. Only fields selected in this definition can be published. The public provider payload may contain additional fields. Link discards them.

```json
{
  "action":"register",
  "app":"orders",
  "name":"incoming",
  "type":"order.paid",
  "workflow":"paid",
  "workflowRevision":"WORKFLOW_REVISION",
  "secret":"INBOUND_SECRET",
  "publish":"resolved",
  "fields":{"order":"input.order","total":"input.total","state":"verify.state"},
  "delayMs":0,
  "maxPending":32
}
```

Save the returned hook revision. The route is `/hooks/orders/incoming`. A provider payload could be `{"type":"order.paid","data":{"order":"A20","total":"18.75"}}`.

The gateway accepts the [Standard Webhooks symmetric signature format](https://github.com/standard-webhooks/standard-webhooks/blob/main/spec/standard-webhooks.md). It verifies HMAC-SHA256 over the exact signed bytes `webhook-id.webhook-timestamp.body`. Use the decoded key bytes. Send the digest as `v1,BASE64_DIGEST` in `webhook-signature`, the delivery ID in `webhook-id` and Unix seconds in `webhook-timestamp`. The ID is 1–128 ASCII letters, digits, underscores or hyphens. Up to four space-separated signatures can be checked. Allow at most five minutes of clock skew. Use one copy of each header, `application/json` and an uncompressed body no larger than 64 KiB. Sign before transmission and preserve the exact bytes.

| Response | Meaning |
| --- | --- |
| 202 | Receipt, encrypted workflow input and eligible targets were committed. The workflow has not necessarily finished |
| 200 | Identical message ID and body already accepted. The earlier receipt is returned |
| 401 or 409 | Invalid proof, expired timestamp, or a reused ID with different bytes |
| 404, 413, 415 or 422 | Missing route, oversized payload, unsupported media or unsupported event data |
| 429 or 503 | Backpressure or unavailable authority. Inspect status, then retry safely with the same ID and payload |

The route accepts at most 120 new receipts per minute and has an independently configurable pending limit of 1–128. The installation caps its workflow queue at 128 active runs. Ingress also checks the outbound queue and 20,000-receipt capacity. Deduplication is scoped to the route. Delivery IDs must remain unique beyond your retry horizon.

## Subscribe a device

Grant the receiving identity access to the app, the exact published event and each requested field. An app grant alone does not authorize delivery. For example, a member who may see the order and status but cannot see totals needs the following rules and an approved profile.

```sh
mlink policy set member:support app orders --effect allow
mlink policy set member:support event orders/resolved --effect allow
mlink policy set member:support event-field orders/resolved/order --effect allow
mlink policy set member:support event-field orders/resolved/state --effect allow
```

Submit the following via the private events command. Use the exact device ID, hook revision and a different secret from the provider's inbound secret. Each subscription selects one fixed URL on an allowed origin. Queries, fragments, credentials and redirects are prohibited. The local test alone uses an explicitly allowed loopback HTTP endpoint.

```json
{
  "action":"subscribe",
  "name":"support",
  "app":"orders",
  "hook":"incoming",
  "revision":"HOOK_REVISION",
  "device":"DEVICE_ID",
  "fields":["order","state"],
  "url":"https://support.example.org/events",
  "secret":"SUBSCRIBER_SECRET",
  "minIntervalMs":1000,
  "maxAttempts":3,
  "retryMs":1000
}
```

There are up to 32 subscribers per route. A new subscriber does not receive prior events. Only a successful workflow can trigger HTTP delivery. Its message contains `type`, `createdAtMs` and the subscriber's projected `data`. The gateway checks the pinned workflow, device, permissions, allowed fields and destination again before sending. Changing the receiving policy invalidates the binding. Recreate it explicitly after review. Do not rely on revocation to undo a message already accepted by a receiver.

## Operate and recover

- **Inspect** with `{"action":"list"}` and `{"action":"status","receipt":"RECEIPT"}`. The latter reports the workflow run, duplicate count, subscriber delivery IDs, attempts, reasons and next retry times. Use workflow history to investigate a failed or uncertain step. The audit stream records lifecycle events without raw payloads or signing secrets.
- **Rotate** with `{"action":"rotate","app":"orders","name":"incoming","secret":"NEW_SECRET","graceSeconds":60}`. The old key may overlap for at most 300 seconds. Zero immediately retires it. For an outbound key change, unsubscribe and configure a fresh binding.
- **Revoke** with `{"action":"unsubscribe","name":"support"}` or `{"action":"withdraw","app":"orders","name":"incoming"}`. Withdrawal stops future intake, queued dispatch and unsent notifications. Restore disables all hooks and targets. Reauthorize the service, inspect prior effects and configure the new installation explicitly.
- **Retry** on network errors, HTTP 408, 429 or 5xx uses bounded backoff and a stable outbound message ID. The body stays the same. Verify the new timestamp and signature on each attempt and deduplicate by message ID. Non-retryable HTTP responses and exhausted attempts move to `dead`. Four independent outbound slots and a minimum interval per subscription bound delivery. The HTTP timeout is five seconds.
- **Redeliver** a dead subscriber message with `{"action":"redeliver","delivery":"DELIVERY_ID"}`. This returns a preview without the values. Inspect the destination, event and field list, then include `"confirm":"PREVIEW_REVISION"` in the same request. Confirmations are single-use. This never re-runs the workflow. A failed source run needs workflow recovery.

Receipts and subscriber attempts are retained for seven days, except an active source run keeps its deduplication record. Delivery requires the original encrypted workflow checkpoint. Workflow history may reach its 1,000-run cap sooner. If the checkpoint is no longer available, delivery fails closed.

Run `python3 tests/events_e2e.py target/debug/mlink target/events-e2e.json` after a locked build. The [redacted receipt](evidence/events.json) covers duplicate intake, interrupted execution, lost receiver acknowledgement, selective delivery, key rotation, field withdrawal, revocation, manual redelivery and backup restore.
