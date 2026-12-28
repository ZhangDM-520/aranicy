# Dynamic Bias

Dynamic nice bias is an optional superset feature that learns small nice
adjustments on top of your static rules based on how tasks actually behave.

## What It Does

Instead of requiring a hand-written rule for every compiler, indexer, or
background tool, `aranicy` observes per-task scheduler statistics and nudges:

- **Bulk / CPU-heavy work** slightly nicer (positive bias, up to `bias.max`, default `+3`).
- **Latency-sensitive / interactive work** slightly less nice (negative bias, down to `bias.min`, default `-1`).

The effective nice applied to a process is:

```text
clamp(rule_nice + bias, -20, 19)
```

Learned bias never overrides PID 1, and it skips any kernel `comm` prefix
listed in `bias.protect` (default: `systemd`, `aranicy`, `dbus-broker`,
`dbus-daemon`, `sshd`, `gdm`, `sddm`, `polkitd`, `elogind`). Explicit rules
still apply to protected names.

## How `aranicy-collectord` Feeds It

`aranicy` owns only its minimal `sched_process_exec` BPF ringbuf for rule
application. The optional, stats-only companion daemon `aranicy-collectord`
attaches to core kernel tracepoints (`sched_switch`, `sched_stat_runtime`,
`sched_waking`, `sched_process_exec`) and serves per-task samples over
`/run/aranicy/collector-stats.sock`. When `bias.enable = false`, `aranicy`
does not connect to `collector-stats.sock` or start the sampler/bias threads.

Because it uses core tracepoints rather than scheduler-specific internals,
learning works on every scheduler, including plain EEVDF and `sched_ext`.

If the collector stops or stops emitting samples:

- Learning pauses (no updates).
- Existing learned biases continue to apply and gradually decay toward `0`
  according to `half_life_s`.
- Kernel threads (`PF_KTHREAD`) are always skipped.

## Key `[bias]` Settings

Edit `/etc/aranicy/config.toml`:

| Key | Default | Meaning |
|---|---|---|
| `enable` | `true` | Enable/disable the bias sampler thread (**restart-only**) |
| `min` | `-1` | Most negative (higher priority) learned nice delta |
| `max` | `3` | Most positive (lower priority) learned nice delta |
| `window_s` | `60` | Classification window length in seconds |
| `deadband_pct` | `15` | Deadband around the population mean score to avoid flapping |
| `min_samples` | `30` | Minimum scored samples per window before classifying |
| `cadence_ms` | `2000` | Polling cadence against the collector (**restart-only**) |
| `max_entries` | `4096` | Maximum tracked comm entries |
| `half_life_s` | `1800` | Wall-time half-life for decaying old confidence and bias |
| `state_path` | `"/var/lib/aranicy/bias-state"` | Persistent JSON snapshot path (**restart-only**) |
| `attack_min_util` | `512` | Aggregate demand floor (1024 = 1 core) required before lowering priority (`0` disables the gate) |
| `starved_min_demand` | `64` | Demand floor for detecting starved responsive tasks |
| `starved_ratio` | `0.5` | Starved when `delivered < ratio * demand` |
| `shadow` | `false` | Run the experimental two-axis lean classifier in log-only shadow mode |
| `protect` | `["systemd", ...]` | `comm` prefixes exempt from learned bias |

Changing any **reconfigurable** `[bias]` key takes effect on
`sudo systemctl reload aranicy`. Changing `enable`, `cadence_ms`, or
`state_path` requires `sudo systemctl restart aranicy`.

## Grouping Related Processes with `[bias.groups]`

Bias history is keyed by kernel `comm` (separate from the executable-based
namespace used by rules). Use `[bias.groups]` regexes to pool related short
processes into a single learned stream — for example, a compiler toolchain's
handoff between `cc1plus`, `as`, `ld`, and `lto1`:

```toml
[bias.groups]
build = "^(cc1.*|lto1.*|collect2|as|ld.*)$"
```

When `[bias.groups]` changes on reload, `aranicy` re-keys existing history
through the updated families.

## Inspecting Bias State

`aranicy dump bias` prints the persisted snapshot from `bias.state_path` (works
unprivileged; on-disk state may lag live memory by up to ~60 seconds):

```sh
aranicy dump bias
```

To verify the collector is actively producing samples:

```sh
sudo aranicy-collectord probe
```

## Disabling Dynamic Bias

To disable learned bias globally, set `enable = false` in `[bias]` inside
`/etc/aranicy/config.toml` and restart:

```toml
[bias]
enable = false
```

```sh
sudo systemctl restart aranicy
```

To disable learned bias for a single process while keeping it enabled globally,
set `bias = false` on its rule in `/etc/aranicy/rules.d/10-local.toml` and
reload:

```toml
[[rule]]
name = "my-realtime-app"
nice = -10
bias = false
```

```sh
sudo systemctl reload aranicy
```
