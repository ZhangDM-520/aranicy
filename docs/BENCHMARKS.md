# Benchmarks — `ananicy-cpp` vs `aranicy` (2026-12-26, tip `5c3df65`)

Controlled, single-session comparison of upstream `ananicy-cpp` (netlink
backend) against `aranicy` at `5c3df65` in both operating modes:

- **`aranicy` (standalone, bias off)**: `[bias] enable = false`,
  `aranicy-collector.service` stopped. Standalone daemon using its own
  `sched_process_exec` BPF ringbuf.
- **`aranicy` (with collector, bias on)**: `[bias] enable = true`, fresh
  `bias-state`, both `aranicy.service` and `aranicy-collector.service` active.

## Environment & build parity

- **Host**: Ryzen AI 9 HX 370 (12C/24T), kernel `7.4.0-rc7-1-zeus` (BORE
  scheduler, no `scx_*` active).
- **Frequency pinning**: `amd_pstate=passive`, `boost=0`, all 24 CPUs pinned
  to **2.0 GHz** (`scaling_min_freq = scaling_max_freq = 2000000`), verified
  unchanged before and after the run.
- **Build flags (matched)**:
  - `aranicy` + `aranicy-collectord` (`rustc` 1.102 nightly, MSRV 1.91):
    `--release --locked`, `RUSTFLAGS="-C target-cpu=x86-64-v3"`,
    `lto=thin`, `codegen-units=1`, `strip=symbols`.
  - `ananicy-cpp` (`clang++` + `lld`): `-O3 -DNDEBUG -march=x86-64-v3 -flto=thin -fuse-ld=lld -s`,
    `-DUSE_BPF_PROC_IMPL=OFF` (upstream default netlink).
- **Harness**: `tools/storm/storm` + `tools/storm/run_bench.py --perf`
  (5 s warm-up discarded, 15 s measurement window, 3 reps per cell, idle
  floor subtracted per rep).
- **Functional proof** (long-lived `ffmpeg` target spawned under each daemon):
  - `ananicy-cpp`: `nice=-1`, `ionice='none: prio 0'` (`/etc/ananicy.d/` corpus)
  - `aranicy` (standalone & bias-on): `nice=19`, `ionice='best-effort: prio 7'` (shipped `config/` corpus)

## Idle baseline (15 s `perf stat`, 2.0 GHz)

| configuration | `instr/s` | approx CPU % (2.0 GHz) | `cs/s` | `VmRSS` |
|---|---:|---:|---:|---:|
| `ananicy-cpp` | 1 015 806 | 0.082% | 22.2 | 15.9 MB |
| **`aranicy` (standalone, bias off)** | **52 860** | **0.017%** | **5.7** | **14.7 MB** |
| `aranicy` (bias on: daemon + collector) | 3 119 502 *(662k + 2.46M)* | 0.149% *(0.053% + 0.096%)* | 29.2 | 21.9 MB *(15.0 + 6.9 MB)* |

Post-storm collector idle (8 s after 8k storm, 15 s window): 10.54 M `instr/s`
(~0.249% CPU), 20.9 `cs/s`, 17.7 MB RSS.

## Storm cells (median `[min–max]` over 3 reps, pinned 2.0 GHz)

### Wall-% of one core (lower is better)

| cell | `ananicy-cpp` | **`aranicy` (standalone, bias off)** | **`aranicy` (bias on, total)** | bias-on breakdown (daemon + collector) |
|---|---:|---:|---:|---:|
| 2 000 execs/s, unruled | 7.47% `[7.13–7.60]` | **2.53%** `[2.40–2.67]` **(2.95× lower)** | **3.93%** `[3.47–4.00]` **(1.90× lower)** | 2.87% + 1.00% |
| 2 000 execs/s, ruled (`ffmpeg`) | 7.47% `[7.40–7.67]` | **4.13%** `[4.07–4.20]` **(1.81× lower)** | **5.53%** `[5.33–6.00]` **(1.35× lower)** | 4.73% + 0.80% |
| 2 000 execs/s, burst-16 unruled | 7.86% `[7.73–8.13]` | **3.13%** `[3.13–3.26]` **(2.51× lower)** | **4.33%** `[4.33–4.80]` **(1.82× lower)** | 3.53% + 0.80% |
| 2 000 execs/s, burst-16 ruled | 7.86% `[7.79–8.19]` | **5.33%** `[5.33–5.40]` **(1.47× lower)** | **6.60%** `[6.53–6.80]` **(1.19× lower)** | 5.86% + 0.73% |
| 8 000 execs/s, unruled | 28.73% `[28.33–28.73]` | **9.93%** `[9.40–10.00]` **(2.89× lower)** | **11.87%** `[11.86–11.93]` **(2.42× lower)** | 10.93% + 1.00% |

### Frequency-independent invariants (`instr/exec`, `cs/exec`, `read/exec`)

| cell | metric | `ananicy-cpp` | **`aranicy` (standalone)** | **`aranicy` (bias on, total)** |
|---|---|---:|---:|---:|
| 2k unruled | `instr/exec` | 119 046 | **18 390** *(6.47× fewer)* | **55 209** *(2.16× fewer)* |
| | `cs/exec` / `read/exec` | 2.78 / 6.99 | **0.95 / 0.00** | **0.94 / 0.02** |
| 2k ruled | `instr/exec` | 118 384 | **42 129** *(2.81× fewer)* | **73 510** *(1.61× fewer)* |
| | `cs/exec` / `read/exec` | 2.75 / 7.00 | **0.91 / 0.00** | **0.90 / 0.02** |
| 2k burst-16 unruled | `instr/exec` | 119 040 | **18 214** *(6.54× fewer)* | **56 414** *(2.11× fewer)* |
| | `cs/exec` / `read/exec` | 2.01 / 6.98 | **0.89 / 0.00** | **0.87 / 0.03** |
| 2k burst-16 ruled | `instr/exec` | 118 796 | **42 146** *(2.82× fewer)* | **75 265** *(1.58× fewer)* |
| | `cs/exec` / `read/exec` | 2.02 / 6.98 | **0.83 / 0.00** | **0.83 / 0.02** |
| 8k unruled | `instr/exec` | 117 961 | **18 693** *(6.31× fewer)* | **30 445** *(3.87× fewer)* |
| | `cs/exec` / `read/exec` | 2.40 / 7.00 | **0.99 / 0.00** | **0.99 / 0.01** |

## Kernel-side BPF accounting (`bpftool prog profile`, 5 s during 2k unruled)

- **`aranicy` (standalone, bias off)**: 1 hook (`on_sched_process_exec`),
  10 003 runs, 67.88 M cycles (**0.68%** of one 2.0 GHz core), 23.05 M
  instructions (~2.30k `instr/exec`).
- **`aranicy` (with collector, bias on)**: 6 hooks total, 356.51 M cycles
  (**3.57%** of one 2.0 GHz core):
  - Daemon `on_sched_process_exec`: 81.84 M cycles (0.82%)
  - Collector `on_sched_switch`: 109.52 M cycles (1.10%, 177 965 runs)
  - Collector `on_sched_waking`: 80.03 M cycles (0.80%, 82 797 runs)
  - Collector `on_sched_stat_runtime`: 63.37 M cycles (0.63%, 119 042 runs)
  - Collector `on_sched_process_exec_account`: 13.96 M cycles (0.14%, 10 004 runs)
  - Collector `on_sched_process_fork`: 7.80 M cycles (0.08%, 10 005 runs)
