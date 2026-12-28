# Writing Rules

Rules live under `/etc/aranicy/rules.d/` as TOML files containing `[[rule]]`
entries. Legacy `*.rules` (JSONL) files are also supported when migrating from
`ananicy-cpp`.

## How Match Identity Works

Unlike `ananicy-cpp`, which keys rules on `basename(argv[0])`, `aranicy`
resolves a process's match name in this fallback order:

1. `basename(/proc/<pid>/exe)` — preferred because a process cannot rewrite it.
2. `basename(argv[0])` — fallback if `/proc/<pid>/exe` is unreadable.
3. Kernel `comm` — final fallback (capped at 15 bytes).

Because `argv[0]` and `comm` are writable by the process itself (`exec -a`,
`prctl(PR_SET_NAME)`), using `/proc/<pid>/exe` prevents processes from evading
their rule or impersonating another rule.

Rule matching order:

1. Exact `name` match (case-sensitive) wins outright.
2. Otherwise, the first matching `name_regex` in sorted file load order wins.

> **Note:** A `name` containing `/` cannot match a basename key (unless it also
> has a valid `name_regex`). `aranicy lint` flags such rules as warnings.

## File Ordering and `10-local.toml`

`rules.d/` is scanned recursively in **sorted path order**. The shipped corpus
is organized as:

- `/etc/aranicy/rules.d/00-default/` — default rule corpus (by category).
- `/etc/aranicy/rules.d/10-local.toml` — local overrides, preserved across
  package upgrades.

Put your custom rules and overrides in `/etc/aranicy/rules.d/10-local.toml` (or
additional files ordered after `00-default/`). Because `10-local.toml` sorts
after `00-default/`, matching definitions in `10-local.toml` override the
shipped defaults.

## Rule Fields

In TOML, omit fields you do not want to set (TOML has no `null` value).

```toml
[[rule]]
name = "my-app"
type = "LowLatency_RT"
nice = -5
ioclass = "best-effort"
ionice = 2
oom_score_adj = -200
```

| Field | Values / Range | Effect |
|---|---|---|
| `name` | string | Exact match key against resolved process name |
| `name_regex` | regex string | Unanchored regex, tried only when no exact `name` matches; compiled once at load |
| `type` | string | References `[types.<name>]` in `types.toml`; explicit rule fields override type defaults |
| `nice` | `-20` to `19` | `setpriority` per task (lower = higher priority) |
| `latency_nice` | `-20` to `19` | `sched_setattr` latency nice (kernel-gated; falls back to `nice`) |
| `sched` | `fifo`, `rr`, `normal`, `other`, `batch`, `idle` | `sched_setscheduler` policy |
| `rtprio` | `0` to `99` | Real-time priority for `fifo`/`rr` (default `1`) |
| `ioclass` | `best-effort`, `realtime`, `idle`, `none` | `ioprio_set` class |
| `ionice` | `0` to `7` | I/O priority level for `best-effort`/`realtime` |
| `cgroup` | string | Move process into `[cgroups.<name>]` defined in `cgroups.toml` |
| `cpuset` | CPU list or alias | CPU affinity, e.g. `"0-3,8-11"` or `big-cores`, `little-cores`, `performance-cores`, `efficiency-cores`, `all-cores`, `llc-N`, `node-N` |
| `oom_score_adj` | `-1000` to `1000` | Writes `/proc/<pid>/oom_score_adj` |
| `autogroup` | `-20` to `19` | Writes the process autogroup nice (superset) |
| `bias` | bool | `false` disables learned nice bias actuation on this name (default `true`) |

### `cpuset` Caveats

- `turbo-cores`, `x3d-cache`, and `x3d-frequency` **parse** for compatibility
  but warn at load and are rejected at apply time (no kernel marker / host-controlled).
- Explicit lists that are malformed or contain no online CPUs on the current
  host warn at load and are denied at apply time.
- On reload, removing `cpuset` from a rule leaves existing affinity alone
  because there is no safe universal default to restore.

## Examples

### Override a shipped rule using a type bundle

```toml
[[rule]]
name = "blender"
type = "Game"
```

### Limit a background tool with a cgroup and idle scheduling

```toml
[[rule]]
name = "backup-worker"
nice = 19
sched = "idle"
ioclass = "idle"
cgroup = "cpu80"
```

### Match a family of binaries with `name_regex`

```toml
[[rule]]
name_regex = "^my-worker-[0-9]+$"
nice = 10
ioclass = "best-effort"
ionice = 6
```

### Opt a process out of learned dynamic bias

```toml
[[rule]]
name = "my-realtime-synth"
nice = -10
bias = false
```

## Testing and Applying Changes

Always test rules before reloading:

```sh
# Check which rule matches a name (dry-run, unprivileged):
aranicy match-test my-app

# Validate the full corpus against this host (exits 1 on any warning/error):
aranicy lint

# Apply config and rules to the running daemon and re-plan live processes:
sudo systemctl reload aranicy
```

For the full rule specification and trust model (remember that the corpus is
root's policy), see [COMPATIBILITY.md](COMPATIBILITY.md).
