# aranicy-collectord

The optional stats-only companion of aranicy. It runs as its own package and
binary because it loads the scheduler-accounting eBPF programs and publishes
per-task samples over `/run/aranicy/collector-stats.sock` for dynamic nice
bias. `aranicy` itself owns a minimal `sched_process_exec` BPF ringbuf
(`crates/aranicy-events/`) and runs standalone with no collector connection when
`bias_enable = false`.

It is licensed GPL-2.0-only (it links `scx_stats` and ships a GPL BPF object);
`aranicy` is GPL-2.0-or-later.

## What it does

One job: per-task scheduler accounting for the daemon's learned nice bias.

| job | hook | output |
|---|---|---|
| per-task accounting | `sched_switch`, `sched_stat_runtime`, `sched_waking` | a periodic sample per task: runtime, runnable time, wakeups issued, wait count, utilisation estimate |

The sample stream is what the daemon's learned nice bias reasons about. With
the collector down, the bias history stops updating, but rule application
continues in `aranicy`, nothing crashes, and the daemon keeps retrying.

## Socket

| socket | direction | consumer |
|---|---|---|
| `/run/aranicy/collector-stats.sock` | collector serves, daemon connects | bias sampling |

`AF_UNIX` `SOCK_STREAM`, created under `RuntimeDirectory=aranicy` by the unit,
and removed on stop.

## Checking it works

```sh
systemctl status aranicy-collector
journalctl -u aranicy-collector -n 20
aranicy-collectord probe                 # one batch of rows, printed and exited
```

`probe` is the honest check: if it prints rows, the BPF programs are attached
and the accounting hooks are firing on this kernel. An empty or missing batch
means the kernel does not route the accounting hooks (some non-`sched_ext`
configurations do not emit `sched_stat_runtime` at all), and the daemon will
print `transport down` in its own journal.

## Privileges

The unit runs as root because eBPF loading needs it. Everything it sends is
plain data over `/run/aranicy/collector-stats.sock`; it never applies a
priority to anything.

## Stopping it

`systemctl stop aranicy-collector` detaches the programs and closes the
sockets; the daemon reports a degraded sampler and keeps retrying with a
backoff. `systemctl restart aranicy-collector` is safe at any time.

## Requirements

* a kernel with `CONFIG_BPF_SYSCALL`, tracepoint support and `sched_ext` (for
  the per-task stats the scheduler exports);
* `libbpf.so` at runtime (the package depends on `libbpf`).
