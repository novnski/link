"""Regenerate a comparison only from independently checked, matched receipts."""

import argparse
import gzip
import json
from collections import Counter
from pathlib import Path

from benchmark_e2e import check, summary


def validate(raw):
    counts = {}
    for name, groups in raw["products"].items():
        check(set(groups) == {"300", "1000"}, "incomplete sizes")
        for size, runs in groups.items():
            check(len(runs) == raw["rounds"], "incomplete rounds")
            for i, run in enumerate(runs):
                observed = Counter(
                    (e["service"], e["tool"], e["key"])
                    for e in run["events"]
                    if e["phase"] == "call"
                )
                expected = Counter()
                jobs = Counter()
                for s in run["samples"]:
                    op, key = s["op"], s["key"]
                    jobs[op] += 1
                    check(
                        s["textBytes"] > 0
                        and s["bodyBytes"] >= s["textBytes"]
                        and s["ms"] >= 0,
                        "missing output",
                    )
                    if op in ("blocked", "removed"):
                        check(s["denial"] is not None, "missing authorization outcome")
                    elif op != "search":
                        check(s["denial"] is None, "unexpected denial")
                        expected[
                            "orders", op if op in ("large", "slow") else "lookup", key
                        ] += 1
                        if op == "multi":
                            expected["billing", "lookup", key] += 1
                check(
                    observed == expected,
                    ("unexpected upstream behavior", name, size, i),
                )
                check(
                    sum(jobs.values()) == run["successful"]
                    and run["unexpectedResults"] == run["forbiddenDispatches"] == 0,
                    "failed run",
                )
                check(
                    jobs == counts.setdefault((size, i), jobs), "mismatched benchmark"
                )
    check(len(raw["shared"]) == raw["rounds"], "incomplete shared trials")


def report(raw):
    validate(raw)
    stats = summary(raw)
    kinds = sorted(raw["products"], reverse=True)
    names = {"link": "Link", "executor": "Executor"}
    title = " | ".join(names[v] for v in kinds)
    sep = " | ".join("---:" for v in kinds)
    lines = [
        "# Verified local results",
        "",
        f"Link `{raw['source'][:10]}` · {raw['machine']['cpu']} · {raw['rounds']} fresh profiles per catalog size and product. See the [method and limitations](../README.md).",
        "",
        "The timings include only completed workloads whose results and provider logs agreed. Values are median / p95 in milliseconds. The raw receipt contains every observed value. This comparison has no hosted or billing data.",
        "",
    ]

    def table(label, items):
        lines.extend([f"| {label} | {title} |", f"| --- | {sep} |"])
        for text, values in items:
            lines.append(
                "| " + text + " | " + " | ".join(str(values[k]) for k in kinds) + " |"
            )
        lines.append("")

    def metric(v):
        return f"{v['median']:,.2f} / {v['p95']:,.2f}"

    table(
        "Local installation",
        [
            (label, {k: f"{raw['distribution'][k][key] / 1e6:.2f} MB" for k in kinds})
            for label, key in [
                ("Normalized ZIP, level 6", "zip6Bytes"),
                ("Installed runtime files", "installedBytes"),
            ]
        ],
    )
    for size in ("300", "1000"):
        lines.extend([f"## {size} tools", ""])
        rows = {k: stats[k][size] for k in kinds}
        table(
            "Startup and administration",
            [
                (label, {k: metric(rows[k]["timing"][field]) for k in kinds})
                for label, field in [
                    ("First start through tool listing", "startupMs"),
                    ("Register both providers", "registrationMs"),
                    ("Restart with catalog", "restartMs"),
                    ("Add three client sessions", "threeAdditionalSessionsMs"),
                    ("Remove and confirm denial", "removeAndConfirmMs"),
                ]
            ]
            + [
                (
                    "Provider process starts, median",
                    {k: rows[k]["providerStarts"]["median"] for k in kinds},
                ),
                (
                    "Setup actions, median",
                    {k: int(rows[k]["timing"]["setupSteps"]["median"]) for k in kinds},
                ),
            ],
        )
        ops = [
            ("First call", "first"),
            ("First call after restart", "cold"),
            ("Repeated single-provider lookup", "warm"),
            ("Lookup after investigation", "mixed"),
            ("Two-provider investigation", "multi"),
            ("Search both catalogs", "search"),
            ("Four simultaneous clients", "parallel"),
            ("Reduce 48 KiB in code", "large"),
            ("Provider sleeps 80 ms", "slow"),
            ("Blocked by rule", "blocked"),
            ("After removal", "removed"),
        ]

        def render(k, op, rows=rows):
            x = rows[k]["operations"][op]
            return f"{metric(x['ms'])} · {int(x['textBytes']['median']):,} B"

        table(
            "Operation · successful per product · median text bytes",
            [
                (
                    f"{label} · {rows['link']['operations'][op]['successful']}",
                    {k: render(k, op) for k in kinds},
                )
                for label, op in ops
            ],
        )
        table(
            "Memory, median across rounds",
            [
                (
                    label,
                    {
                        k: f"{rows[k][group][field]['median'] / 1e6:.2f} MB"
                        for k in kinds
                    },
                )
                for label, group, field in [
                    ("Loaded gateway, idle", "idle", "gatewayPhysical"),
                    ("Gateway lifetime peak", "peaks", "gatewayHighWater"),
                    ("Full process tree, sampled peak", "peaks", "treePhysical"),
                    ("Full process tree RSS, sampled peak", "peaks", "treeRss"),
                ]
            ],
        )
        lines.extend(
            [
                f"Each product returned {rows['link']['validatedResults']:,} expected outcomes at this size. No forbidden dispatches reached the synthetic providers.",
                "",
            ]
        )
    lines.extend(
        [
            "## Additional Link workspace exercise",
            "",
            "These are local simulations of distinct devices. No equivalent hosted run was attempted.",
            "",
            "| Step | Median / p95, ms |",
            "| --- | ---: |",
        ]
    )
    for name, key in [
        ("First member and authenticated read", "firstMemberMs"),
        ("Second member and authenticated read", "secondMemberMs"),
        ("Publish to both subscription events", "publicationToBothNotificationsMs"),
        ("Remove skill permission and confirm", "permissionChangeMs"),
        ("Revoke and confirm rejection", "deviceRevocationMs"),
        ("Pair replacement", "replacementDeviceMs"),
    ]:
        lines.append(f"| {name} | {metric(stats['linkShared'][key])} |")
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    path = parser.parse_args().folder
    with gzip.open(path / "raw.json.gz", "rt") as data:
        raw = json.load(data)
    check(
        summary(raw) == json.loads((path / "summary.json").read_text())["summary"],
        "stale summary",
    )
    (path / "results.md").write_text(report(raw))
