# Verified local results

Link `0f0a60f912` · Apple M3 Max · 6 fresh profiles per catalog size and product. See the [method and limitations](../README.md).

The timings include only completed workloads whose results and provider logs agreed. Values are median / p95 in milliseconds. The raw receipt contains every observed value. This comparison has no hosted or billing data.

| Local installation | Link | Executor |
| --- | ---: | ---: |
| Normalized ZIP, level 6 | 4.99 MB | 74.84 MB |
| Installed runtime files | 12.32 MB | 252.26 MB |

## 300 tools

| Startup and administration | Link | Executor |
| --- | ---: | ---: |
| First start through tool listing | 29.21 / 41.87 | 294.33 / 333.85 |
| Register both providers | 118.03 / 126.99 | 2,274.36 / 2,400.86 |
| Restart with catalog | 16.06 / 16.39 | 300.04 / 307.05 |
| Add three client sessions | 4.55 / 8.07 | 16.38 / 20.66 |
| Remove and confirm denial | 29.43 / 32.59 | 514.97 / 619.92 |
| Provider process starts, median | 4.0 | 11.0 |
| Setup actions, median | 4 | 8 |

| Operation · successful per product · median text bytes | Link | Executor |
| --- | ---: | ---: |
| First call · 6 | 1.90 / 2.06 · 192 B | 34.12 / 37.78 · 11 B |
| First call after restart · 6 | 26.81 / 30.51 · 193 B | 91.20 / 103.96 · 11 B |
| Repeated single-provider lookup · 72 | 1.43 / 2.24 · 192 B | 6.00 / 9.73 · 11 B |
| Lookup after investigation · 72 | 1.23 / 2.00 · 192 B | 4.32 / 8.19 · 11 B |
| Two-provider investigation · 72 | 1.74 / 20.64 · 289 B | 9.79 / 32.81 · 37 B |
| Search both catalogs · 72 | 1.21 / 2.03 · 183 B | 9.22 / 16.12 · 75 B |
| Four simultaneous clients · 288 | 1.49 / 2.49 · 192 B | 11.49 / 38.13 · 11 B |
| Reduce 48 KiB in code · 24 | 3.03 / 4.34 · 183 B | 6.49 / 9.40 · 5 B |
| Provider sleeps 80 ms · 24 | 87.49 / 88.48 · 191 B | 91.03 / 92.07 · 11 B |
| Blocked by rule · 6 | 2.20 / 2.75 · 255 B | 4.33 / 8.88 · 300 B |
| After removal · 6 | 1.64 / 1.91 · 250 B | 4.70 / 9.47 · 215 B |

| Memory, median across rounds | Link | Executor |
| --- | ---: | ---: |
| Loaded gateway, idle | 4.82 MB | 136.23 MB |
| Gateway lifetime peak | 7.22 MB | 255.12 MB |
| Full process tree, sampled peak | 25.61 MB | 275.66 MB |
| Full process tree RSS, sampled peak | 51.00 MB | 392.38 MB |

Each product returned 648 expected outcomes at this size. No forbidden dispatches reached the synthetic providers.

## 1000 tools

| Startup and administration | Link | Executor |
| --- | ---: | ---: |
| First start through tool listing | 27.77 / 35.55 | 286.07 / 294.69 |
| Register both providers | 215.85 / 251.55 | 2,348.14 / 2,375.66 |
| Restart with catalog | 15.83 / 17.43 | 291.29 / 305.82 |
| Add three client sessions | 4.53 / 7.66 | 13.71 / 18.76 |
| Remove and confirm denial | 125.35 / 128.36 | 516.26 / 536.84 |
| Provider process starts, median | 4.0 | 12.0 |
| Setup actions, median | 4 | 8 |

| Operation · successful per product · median text bytes | Link | Executor |
| --- | ---: | ---: |
| First call · 6 | 2.02 / 2.33 · 192 B | 34.27 / 36.83 · 11 B |
| First call after restart · 6 | 27.12 / 30.09 · 193 B | 90.88 / 101.10 · 11 B |
| Repeated single-provider lookup · 72 | 1.35 / 2.27 · 192 B | 5.68 / 10.59 · 11 B |
| Lookup after investigation · 72 | 1.18 / 1.67 · 192 B | 4.20 / 6.07 · 11 B |
| Two-provider investigation · 72 | 1.66 / 21.45 · 289 B | 9.84 / 34.87 · 37 B |
| Search both catalogs · 72 | 1.28 / 3.26 · 183 B | 17.93 / 27.61 · 75 B |
| Four simultaneous clients · 288 | 1.44 / 2.04 · 192 B | 10.42 / 38.77 · 11 B |
| Reduce 48 KiB in code · 24 | 2.90 / 3.57 · 183 B | 5.99 / 13.61 · 5 B |
| Provider sleeps 80 ms · 24 | 87.30 / 88.51 · 191 B | 91.49 / 96.67 · 11 B |
| Blocked by rule · 6 | 2.54 / 2.64 · 255 B | 4.17 / 4.48 · 300 B |
| After removal · 6 | 1.40 / 1.52 · 250 B | 3.96 / 8.30 · 215 B |

| Memory, median across rounds | Link | Executor |
| --- | ---: | ---: |
| Loaded gateway, idle | 4.73 MB | 136.78 MB |
| Gateway lifetime peak | 9.84 MB | 298.89 MB |
| Full process tree, sampled peak | 30.00 MB | 320.04 MB |
| Full process tree RSS, sampled peak | 54.89 MB | 430.98 MB |

Each product returned 648 expected outcomes at this size. No forbidden dispatches reached the synthetic providers.

## Additional Link workspace exercise

These are local simulations of distinct devices. No equivalent hosted run was attempted.

| Step | Median / p95, ms |
| --- | ---: |
| First member and authenticated read | 25.11 / 31.80 |
| Second member and authenticated read | 24.28 / 28.92 |
| Publish to both subscription events | 181.98 / 183.15 |
| Remove skill permission and confirm | 15.46 / 19.25 |
| Revoke and confirm rejection | 12.34 / 16.70 |
| Pair replacement | 6.76 / 7.21 |
