---
title: "Benchmarks"
weight: 6
description: "superd vs supervisord vs pm2 on identical workloads: footprint, control-plane latency, log drain, stability, and security posture — reproducible from the open benchmark suite."
---

superd is measured against supervisord and pm2 on identical workloads: the same payload binary, the same process counts, the same crash seeds, the same disk — switching only the process manager. The suite, its methodology, and every raw CSV are open source in [`tools/benchmark/`](https://github.com/schiplat/super/tree/master/tools/benchmark); every number below can be regenerated with the commands at the end of this page.

## What each workload proves

| ID | Workload | Scale | Primary question |
|----|----------|-------|------------------|
| RES-1 | Idle processes + RSS gradient (50/200/500) | 50–500 | Does the daemon stay lean as the managed set grows? |
| RES-2 / STB-4 | Log flood (10 processes writing continuously) | 10 | Does the manager drain child output without backpressure? |
| STB-1 | Random crash churn (autorestart) | 30 | Does the daemon survive its children crashing? |
| STB-2 | Memory-eating children capped at 64 MiB | 10 | Does the daemon stay alive and bounded under misbehaving children? |
| STB-3 | Idle soak | 50, 180 s | Does the daemon leak? (pre-registered primary metric) |
| MGT-1/2/3 | Cold poll, status query, hot reload via official CLIs | 50 | How fast is the control plane? |
| SEC | Listen surface, unauthenticated access probes | — | What does a day-0 deployment expose? |

## Fairness rules

- **One payload binary** (`tools/benchmark/payloads`) drives every arm — only the process manager differs.
- **superd OSS vs licensed is the same binary**: the licensed arm loads the `notify` + `isolation` plugins and a license; the OSS arm runs the identical executable without them. The delta between the two arms is the licensed-mode cost.
- Drop-caches and load/memory gates between scenarios; pre-registered primary metrics; crash seeds shared across arms.
- **Honest limits**: numbers come from a single-host interleaved run on a 4 vCPU / 7.8 GiB lab host (Debian 13, x86_64). They are medians over sampling windows on that host — read them as *relative comparisons*, not absolute promises for your hardware. The formal topology (one arm per host, three rounds) is defined in [`BENCHMARK_PLAN.md`](https://github.com/schiplat/super/blob/master/tools/benchmark/BENCHMARK_PLAN.md).

## Versions

| Arm | Version |
|-----|---------|
| superd (OSS / licensed) | 1.10.2 |
| supervisord | 4.2.5 (Debian) |
| pm2 | 7.1.4 |

## 1. Footprint stays flat as the managed set grows

Daemon RSS (median over the sampling window), idle children:

| Managed processes | superd (OSS) | superd (licensed) | supervisord | pm2 |
|-------------------|--------------|-------------------|-------------|-----|
| 50  | 21.2 MB | 33.4 MB | 24.5 MB | 66.0 MB |
| 200 | 25.5 MB | 38.1 MB | 27.2 MB | 81.3 MB |
| 500 | 36.9 MB | 47.2 MB | 32.5 MB | 116.4 MB |

superd's daemon grows **+15 MB from 50 → 500 processes**; pm2 grows +50 MB over the same range.

## 2. Daemon RSS across hostile scenarios

Median daemon RSS (MB) per scenario — floods, crash churn, memory pressure, and management ops do not move superd's daemon more than ±1 MB around its idle baseline:

| Scenario | superd (OSS) | superd (licensed) | supervisord | pm2 |
|----------|--------------|-------------------|-------------|-----|
| Log flood (30 s) | 20.8 | 32.5 | 23.9 | 137.1 |
| Crash churn (30 children) | 20.7 | 33.2 | 24.4 | 96.4 |
| Memory-cap pressure (10 × 64 MiB) | 19.9 | 31.9 | 23.7 | 65.1 |
| Idle soak (180 s) | 20.9 | 33.3 | 24.5 | 65.5 |
| Sustained log (60 s) | 20.9 | 33.0 | 23.9 | 139.2 |
| Management ops | 21.2 | 33.4 | 27.2 | 71.6 |

## 3. Control-plane latency (official CLIs)

| Operation | superd (OSS) | superd (licensed) | supervisord | pm2 |
|-----------|--------------|-------------------|-------------|-----|
| Status query, p50 / p95 | **4.2 / 6.5 ms** | 4.3 / 6.8 ms | 113 / 118 ms | 106 / 112 ms |
| Hot reload | **3.9 ms** | 4.2 ms | 235.6 ms | 97.6 ms |

The licensed mode costs nothing here.

## 4. Log drain under flood

Per-child drain throughput while ten children write logs as fast as they can (medians):

| | superd | supervisord | pm2 |
|--|--------|-------------|-----|
| 30 s burst | **814k lines/s** | 3.37M lines/s | n/a¹ |
| 60 s sustained | **694k lines/s** | 3.30M lines/s | 1.20M lines/s² |

¹ pm2's daemon spawn failed repeatedly during the burst window on this host; its sustained number (², stdout routed to `/dev/null` because its rotation module produced no rotation events under flood) is reported from the 60-second scenario.

What this says: superd drains **814k lines/s per child in a burst and sustains 694k** — roughly 28 MB/s per child — while timestamping every line, streaming to WebSocket subscribers, and rotating on disk. A raw-file writer (supervisord's capture path) drains faster because it does none of that work; the gap is the cost of the features, and it is disclosed rather than hidden. Before the current logger (two optimization PRs: batched writes, zero-copy line handling — [1f89c21](https://github.com/schiplat/super/commit/1f89c21), [2ead928](https://github.com/schiplat/super/commit/2ead928)), this number was **6k lines/s**.

## 5. Stability

- **Crash churn (STB-1, 30 children crashing at random intervals, 60 s):** the daemon stays alive and keeps restarting children; daemon RSS drift ≤ 0.4 MB during churn.
- **Memory-cap pressure (STB-2, ten children eating to their 64 MiB caps):** daemon alive, total tree RSS bounded (~870 MB = the ten capped children plus the daemon).
- **Idle soak (STB-3, 180 s, 50 children — pre-registered no-leak metric):** superd daemon RSS drift ≈ **0.0 MB** (supervisord: 0.1 MB).

## 6. Security posture (day-0 facts)

| Probe | superd (OSS) | superd (licensed) | supervisord | pm2 |
|-------|--------------|-------------------|-------------|-----|
| Listening sockets on a fresh instance | **0** | **0** | 1 (inet_http_server, required by its CLI) | 0 (private unix socket) |
| Unauthenticated HTTP against the control plane | refused (fail-closed) | refused | n/a | n/a |

## 7. What the licensed mode costs

| Dimension | OSS → licensed delta |
|-----------|----------------------|
| Daemon RSS | **+12 MB, flat across every scenario** (the two plugin runtimes, loaded) |
| Control-plane latency | +0.1 ms (within noise) |
| Log drain | −5% |
| Everything else measured | no measurable change |

## 8. Reproduce it

```bash
git clone https://github.com/schiplat/super.git && cd super/tools/benchmark
cargo build --release
# one arm per host (formal, three rounds):
BENCH_ARM=super-oss PHASE=B ./benchmark_all.sh
# interleaved smoke on one host (what this page used):
MODE=colocated PHASE=A ./benchmark_all.sh
```

Comparison arms need `supervisord` + `supervisorctl` (apt) and `pm2` (npm). Workload definitions and the pre-registered metrics live in [`BENCHMARK_PLAN.md`](https://github.com/schiplat/super/blob/master/tools/benchmark/BENCHMARK_PLAN.md).
