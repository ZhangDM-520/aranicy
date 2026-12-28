# Configuration

`aranicy` uses a table-based TOML layout under `/etc/aranicy/`. Legacy
`ananicy-cpp` files (`ananicy.conf`, `*.rules`, `*.types`, `*.cgroups`) remain
supported for migration and fallback.

## Filesystem Layout

| Path | Purpose |
|---|---|
| `/etc/aranicy/config.toml` | Daemon, apply, collector, and dynamic bias settings |
| `/etc/aranicy/types.toml` (and `types.d/*.toml`) | Reusable `[types.<name>]` bundles referenced by rules |
| `/etc/aranicy/cgroups.toml` (and `cgroups.d/*.toml`) | `[cgroups.<name>]` definitions (`cpu_quota`) |
| `/etc/aranicy/rules.d/**/*.toml` | `[[rule]]` definitions, scanned recursively in sorted path order |
| `/etc/aranicy/rules.d/10-local.toml` | Local user overrides (preserved across package upgrades) |

## Environment Variables and Flags

Config and rules paths resolve in this order (first set wins):

1. CLI flags: `--config <path>` and `--config-dir <dir>`
2. Native env vars: `ARANICY_CONF` and `ARANICY_CONFDIR`
3. Legacy fallbacks: `ANANICY_RS_CONF` / `ANANICY_RS_CONFDIR`, then
   `ANANICY_CPP_CONF` / `ANANICY_CPP_CONFDIR`
4. Defaults: `/etc/aranicy/config.toml` (falling back to `ananicy.conf`) and
   `/etc/aranicy`

## `config.toml` Sections

### `[daemon]`

Controls loading gates, drift scan cadence, and logging.

```toml
[daemon]
check_freq = 60
loglevel = "info"
log_applied_rule = false
cgroup_load = true
type_load = true
rule_load = true
```

- `check_freq`: interval (seconds) for the periodic drift scan across live processes.
- `loglevel`: one of `trace`, `debug`, `info`, `warn`, `error`, `critical`, `off`.
- `log_applied_rule`: log applied rule actions when `true` (default `false`).
- `cgroup_load`, `type_load`, `rule_load`: enable or disable loading each layer.
- `x3d_mode`: accepted for `ananicy-cpp` compatibility (`auto`, `cache`, `frequency`)
  but **never applied** (3D V-Cache mode is host-controlled); warned at load.

### `[apply]`

Per-dimension switches controlling which attributes the daemon actually applies.

```toml
[apply]
nice = true
latnice = true
ionice = true
sched = true
oom_score_adj = true
cgroup = true
cpuset = true
autogroup = true
cgroup_realtime_workaround = true
```

In legacy `ananicy.conf`, these use the `apply_` prefix (e.g. `apply_nice = true`;
`apply_ioclass` is an alias for `apply_ionice`).

### `[collector]`

Unix domain socket path for `aranicy-collectord`.

```toml
[collector]
stats_socket = "/run/aranicy/collector-stats.sock"
```

`events_socket` and `wait_ms` are accepted for compatibility only and are
deprecated no-ops (`aranicy` owns its own `sched_process_exec` BPF ringbuf and
does not wait for `aranicy-collectord`).

In legacy `ananicy.conf`, these are `bias_collector_socket` (plus deprecated
no-ops `collector_events_socket` and `collector_wait_ms`).

### `[bias]` and `[bias.groups]`

Configures the optional learned nice bias engine. See
[Dynamic Bias](dynamic-bias.md) for a plain-English explanation of each knob.

```toml
[bias]
enable = true
min = -1
max = 3
window_s = 60
deadband_pct = 15
min_samples = 30
cadence_ms = 2000
max_entries = 4096
half_life_s = 1800
state_path = "/var/lib/aranicy/bias-state"
attack_min_util = 512
starved_min_demand = 64
starved_ratio = 0.5
shadow = false
lean_stage_min_ns = 64000
lean_hop_hz = 100
protect = ["systemd", "aranicy", "dbus-broker", "dbus-daemon", "sshd", "gdm", "sddm", "polkitd", "elogind"]

[bias.groups]
build = "^(cc1.*|lto1.*|collect2|as|ld.*)$"
```

## `types.toml`

Type bundles let multiple rules share defaults without repeating fields. Any
field set directly on a `[[rule]]` overrides its type bundle.

```toml
[types.BG_CPU]
nice = 8
sched = "idle"
ioclass = "best-effort"

[types.Game]
nice = -6
sched = "normal"
ioclass = "best-effort"

[types.OOM_NO_KILL]
oom_score_adj = -1000
```

## `cgroups.toml`

Defines cgroup v2 directories and their CPU quota (`cpu_quota` is a percentage
of **all** CPUs, written to `cpu.max` with a 100 ms period):

```toml
[cgroups.cpu80]
cpu_quota = 80

[cgroups.cpu85]
cpu_quota = 85

[cgroups.cpu90]
cpu_quota = 90
```

If two definitions share a name, the later-loaded file replaces the earlier one.
`aranicy dump cgroups` shows both the declared quota and the live kernel value.

## Reloading Live vs Restarting

Reload config, rules, types, cgroups, and re-plan running processes with:

```sh
sudo systemctl reload aranicy
# or directly:
sudo aranicy --reload
```

`--reload` requires root (it verifies the pidfile is locked by a running
`aranicy` process before sending `SIGHUP`). It logs any restart-only keys that
changed instead of pretending they took effect.

Every config key in `CONFIG_KEYS` (`crates/aranicy-daemon/src/config.rs`) falls
into one of these categories:

| Liveness | Keys |
|---|---|
| **Live** (re-read per event / drift scan or load pass) | `check_freq`, `cgroup_load`, `type_load`, `rule_load`, `apply_nice`, `apply_latnice`, `apply_ionice` (`apply_ioclass`), `apply_sched`, `apply_oom_score_adj`, `apply_cgroup`, `apply_cpuset`, `apply_autogroup`, `cgroup_realtime_workaround`, `log_applied_rule`, `bias_protect` |
| **Reconfigurable** (applied to running bias engine without restart) | `bias_min`, `bias_max`, `bias_window_s`, `bias_deadband_pct`, `bias_min_samples`, `bias_max_entries`, `bias_half_life_s`, `bias_starved_min_demand`, `bias_starved_ratio`, `bias_attack_min_util`, `bias_shadow`, `bias_lean_stage_min_ns`, `bias_lean_hop_hz`, `bias_group.*` |
| **Restart-only** (captured at startup; run `systemctl restart aranicy`) | `loglevel`, `bias_enable`, `bias_cadence_ms`, `bias_state_path`, `bias_collector_socket`, `collector_events_socket`, `collector_wait_ms` |
| **Accepted-only** (inert; warned at load) | `x3d_mode` |

When `bias_group.*` changes on reload, history is re-keyed through the new
regex families. For full reload and reconciliation semantics (including how
removed rules release attributes), see [COMPATIBILITY.md](COMPATIBILITY.md).
