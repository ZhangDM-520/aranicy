# Scope

This document defines what `aranicy` is and is not.

## In scope

- **Exec-time policy daemon (`aranicy`, GPL-2.0-or-later):** Applies `nice`,
  `latency_nice`, `sched`, `ioclass`/`ionice`, `oom_score_adj`, `cgroup`,
  `cpuset`, and `autogroup` policies to processes at exec time, with periodic
  drift correction and live reload (`SIGHUP`).
- **Scheduler-agnostic BPF collector (`aranicy-collectord`, GPL-2.0-only):**
  Owns every BPF program (`sched_process_exec` and per-task accounting) and
  serves exec frames and `scx_stats` per-task samples over Unix sockets under
  `/run/aranicy/`.
- **Optional dynamic nice bias:** Learns per-`comm` nice deltas from
  per-task scheduler samples, applies `clamp(rule_nice + bias, -20, 19)` with
  closed-loop verification, and degrades gracefully when no stats surface is
  available.
- **Rule compatibility:** Native TOML configuration and rule corpus under
  `/etc/aranicy/`, plus legacy ananicy JSONL rules, types, cgroups, and
  `aranicy migrate`.
- **Hard performance budget:** Zero-allocation hot path using stack buffers
  (`StackPath`, `FrameBuf`), no per-event logging, and measured parity against
  or better than `ananicy-cpp` under heavy process spawning (see
  [docs/BENCHMARKS.md](docs/BENCHMARKS.md)).

## Out of scope

- **Replacing the kernel scheduler:** `aranicy` adjusts task attributes and
  cgroups; it does not implement scheduling policies or manage `sched_ext`
  schedulers such as `scx_lavd`.
- **Container or cgroup orchestration:** It places matched processes into
  configured cgroups and cpusets; it does not manage container lifecycles,
  resource accounting, or system-wide systemd slice hierarchies.
- **GUI or desktop applets:** `aranicy` is a headless daemon and CLI tool
  (`lint`, `match-test`, `dump`, `migrate`).
- **Mixing licenses across workspaces:** GPL-2.0-only code from `collector/`
  must never be copied or imported into the GPL-2.0-or-later root workspace
  (`crates/`).
