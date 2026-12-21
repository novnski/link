# Durable workflows

Use a workflow when a sequence of reviewed app tools must survive a restart. Use ordinary [code mode](operations.md) for an interactive investigation. A live JavaScript stack and short-lived MCP task stay in their current process. The workflow runner stores a bounded sequence and encrypted data checkpoints in the installation database.

## Define a workflow

Use `mlink workflow --file -` on the private gateway with a JSON request on standard input. The equivalent private path is `POST /v1/workflows`. Pair a dedicated service identity, allow only its required app and tools, bind its accounts, then pin that device ID. Keep credentials in Link account bindings. Choose an immutable script deployment whose tools implement the response contract below.

```json
{
  "action": "define",
  "expected": "*",
  "definition": {
    "version": 1,
    "name": "fulfil",
    "app": "orders",
    "device": "REPLACE_WITH_SERVICE_DEVICE_ID",
    "fields": ["order"],
    "destinations": ["orders.example.org"],
    "lifetimeMs": 3600000,
    "steps": [
      {
        "name": "lookup", "kind": "read", "tool": "lookup",
        "args": {"id": "input.order"}, "keep": ["shipment"],
        "maxAttempts": 3, "retryMs": 1000
      },
      {"name": "settle", "kind": "wait", "delayMs": 30000},
      {
        "name": "dispatch", "kind": "write", "tool": "ship",
        "args": {"id": "lookup.shipment"}, "keep": ["receipt"],
        "reviewMs": 300000, "idempotencyField": "key", "maxAttempts": 2
      }
    ]
  }
}
```

The first definition uses `expected` equal to `*`. To replace it, submit the current revision. Every definition pins the deployment, service policy, device credential and account aliases. The gateway only reads declared scalar input fields and explicitly kept fields from earlier steps. Never store provider secrets there. Step names must be distinct. Choose `read` for a query and `write` for a mutation. A tool requiring approval must have a positive review deadline. A write without a provider idempotency key must require review and cannot retry.

For a recurring run, add a `schedule` object to the definition. For example, `{"kind":"cron","spec":"0 9 * * 1-5","input":{"order":"demo"}}` runs on weekdays at 09:00 UTC. For an interval, use `{"kind":"interval","spec":"600","input":{"order":"demo"}}`. Interval values are seconds from 10 to 31,536,000. After sleep the runner coalesces overdue occurrences into one run and computes the next occurrence from wake time. It does not backfill every missed tick. Existing app cron and interval schedules stay independent.

## Run and observe

Use these JSON requests with the same CLI. Substitute the exact returned identifiers.

| Request | Result |
| --- | --- |
| `{"action":"list"}` | Definitions, next timers and up to 128 recent runs |
| `{"action":"start","name":"fulfil","revision":"REV","input":{"order":"A20"}}` | A new run with a durable ID |
| `{"action":"status","run":"RUN"}` | State, step, attempt, completed checkpoint count, deadlines, actor and reason |
| `{"action":"history","run":"RUN"}` | Ordered redacted transitions, account aliases and reviewer |
| `{"action":"review-link","run":"RUN"}` | A one-use link for a signed-in reviewer, bound to the run and current step |
| `{"action":"review","run":"RUN","step":"dispatch","review":"REVIEW","decision":"accept"}` | Private operator decision for that exact pending step. Use `decline` to stop |
| `{"action":"cancel","run":"RUN"}` | Stop queued or waiting work |
| `{"action":"withdraw","name":"fulfil","revision":"REV"}` | Disable new intake and prevent future dispatch on the old revision |

For a delayed start, include `delayMs` and `maxLatenessMs`. Once the allowed start window is missed the run becomes `skipped`. A wait within a workflow resumes once, provided the lifetime and authorizations are still valid. Times such as `nextAt` are Unix milliseconds. A running provider request may have taken effect already. Wait for a definite result before trying to cancel it. The console can show a requested review link to eligible reviewers.

## Provider outcomes and recovery

A tool returns a small object. An example success is `{"status":"ok","data":{"shipment":"s-42"}}`. Only keys listed in `keep` survive in the protected checkpoint. On a write, the tool must forward the stable `idempotencyField` value to a provider that honors it. This value stays the same for this run and step across retries. If a provider has no idempotency mechanism, use a single reviewed attempt.

| Provider result or interruption | Next action |
| --- | --- |
| Confirmed success | Atomically record selected outputs and advance the step |
| `retry` on a read, or a read interrupted before confirmation | Retry with bounded backoff up to the attempt limit |
| `not_delivered` with a provider-supported write key | Retry using the same key after confirmed non-delivery. Repeated human approval is required if configured |
| `permanent` | Stop with a failure reason |
| Timeout, ambiguous reply, lost process or invalid checkpoint after possible write | Enter `uncertain`. Do not retry automatically |
| Approval expiry, cancelled run, revoked service, rotated account, changed profile, upgrade or rollback | Stop or refuse the stale decision. Reauthorize and create a new definition if needed |

When a write is uncertain, compare the provider receipt and activity history. A single operator can claim reconciliation with `{"action":"reconcile","run":"RUN","receipt":"CURRENT_RECEIPT","outcome":"delivered","fields":{"receipt":"provider-confirmed"}}`. Supply the exact projected fields. Only if the provider confirms non-delivery, choose `not_delivered` with the same current receipt to request a bounded retry. Use `abandon` to end unresolved work without sending it again. A superseded receipt cannot advance the run. If the deployment or authority has changed, reconcile externally and abandon the obsolete run.

At most four steps are dispatched concurrently. A claim expires after 35 seconds, longer than the 30-second step budget. A restart recovers abandoned claims immediately. Each installation accepts 256 named definitions, 128 active runs, 32 steps per definition, five attempts per step, 16 KiB per field collection and 64 KiB per encrypted checkpoint. Review deadlines are at most ten minutes and a run's configured lifetime is at most 30 days. Uncertain outcomes need explicit resolution. Terminal history is pruned to 1,000 runs or seven days, whichever is reached first. A restored backup disables schedules and definitions, cancels nonterminal runs and invalidates old browser authority. Confirm previous provider effects before re-enabling work.

Repeat the [failure matrix](evidence/workflows.json) using `python3 tests/workflow_e2e.py target/debug/mlink target/workflow-e2e.json`. The fixture uses a local provider with service authentication, a controlled crash after external delivery, competing reconciliation attempts, revoked authority, expired review and a restored installation.
