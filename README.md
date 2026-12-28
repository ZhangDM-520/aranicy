<p align="center">
  <img src="docs/assets/banner.svg" alt="aranicy banner" width="100%">
</p>

# aranicy

Auto-nice daemon in Rust: applies nice / ionice / sched / cgroup / cpuset
policies to processes at exec time, driven by ananicy-compatible TOML and
legacy JSONL rules.

Why it exists: ananicy-cpp burns more than one core under heavy process
spawning (measured: 13.7% of one core at 2 000 execs/s and 44.9% at 12 000,
with algorithmic amplifiers waiting at higher rates — see
[docs/BENCHMARKS.md](docs/BENCHMARKS.md)). The measured Rust candidate
(`JohnRTitor/ananicy-rs`) is worse on this kernel: its netlink build spins a
full core at idle and its eBPF path never delivers events. aranicy is a
clean-room rewrite with a hard performance budget for **what the package
installs — the daemon *and* its collector**: measured **12.3% of one core at
2 000 execs/s** (6.1 + 6.2) on the benchmark host, against ananicy-cpp's
13.7% for one process. The 2.28% and 24.4 k instructions-per-exec figures in
BENCHMARKS.md describe the retired single-process architecture and are kept
for comparison only.

## Design in one paragraph

A single `sched_process_exec` eBPF tracepoint (fork/exit are never
subscribed); every event resolves its name from `/proc/<pid>/exe` (one
stack-buffered `readlink`) followed by an O(1) `HashMap` lookup. The
executable, not `argv[0]` or `comm`: both of those are writable by the task
itself (`exec -a`, `prctl(PR_SET_NAME)`), so a name taken from them is a
name the process chose — it can evade its own rule or borrow someone else's.
`basename(argv[0])` and the kernel comm remain as fallbacks for when
`/proc/<pid>/exe` is unreadable. Rules are
flattened into small `Copy`-friendly policy structs at load and `name_regex`
patterns are compiled once at load; the apply layer walks `/proc/<pid>/task`
once per process and issues syscalls only; failures are counted, not logged
per event.

Optional superset: **dynamic nice bias** — per-name nice deltas learned from
`sched_ext` per-task scheduler samples (`scx_lavd`/`scx_mavd` today; the
sampler schema-binds whatever per-task `scx_stats` surface the running
scheduler exposes) — bulk work nudged nicer, latency-sensitive work less
nice, applied as `clamp(rule_nice + bias, -20, 19)` with closed-loop
verification against the observed nice and half-life-capped history.
No per-task stats → no learning,
but learned biases keep applying and age out gracefully
([docs/COMPATIBILITY.md](docs/COMPATIBILITY.md)).

## Status

Implemented and benchmarked (2026-10-22). The headline number is the one that
describes what you install: **12.3% of one core at 2 000 execs/s for the pair**
(daemon 6.1 + collector 6.2) on the benchmark host, against ananicy-cpp's
13.7% for a single process. The older figures — 2.28% and "6.0× cheaper" —
measure the retired single-process architecture and are kept in
BENCHMARKS.md for comparison only; do not read them as this build's cost.

Both numbers carry their conditions: a uniform paced storm on an otherwise
idle 12-core host, no rule corpus. Real workloads differ — a parallel build
delivers 2 000-5 000 execs/s in clustered bursts, the bias engine's window
work scales with the observed task count, and on a 2-vCPU box the same
absolute cost is a larger share of a core. The budget is a target for the
storm protocol, not a guarantee for your machine; measure your own with
`pidstat -p $(pgrep aranicy),$(pgrep aranicy-collectord)` (the `tools/storm/`
harness is in the source tree, not in the package). Count the gate yourself:
`cargo test --workspace` (daemon crates) plus `cd collector && cargo test`
(the BPF half). See [docs/BENCHMARKS.md](docs/BENCHMARKS.md) for the full
measurement protocol and results.

- Compatibility surface: [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md)
- Measurements and acceptance target: [docs/BENCHMARKS.md](docs/BENCHMARKS.md)
- Benchmark harness: `tools/storm/` in the source tree (not shipped)

## Build

```sh
cargo build --release
sudo ./target/release/aranicy start        # root required
./target/release/aranicy dump rules        # unprivileged inspection
./target/release/aranicy dump bias         # dynamic-nice bias state (superset)
```

## Packages

Two packages are built from this tree:

| package | license | role |
|---|---|---|
| `aranicy` | GPL-2.0-or-later | the auto-nice daemon (rules, apply, bias engine) |
| `aranicy-collector` | GPL-2.0-only | `aranicy-collectord`, the scheduler-agnostic BPF statistics collector |

The collector is optional and stats-only (`collector-stats.sock`). `aranicy`
owns its own minimal `sched_process_exec` BPF ringbuf and runs standalone when
`bias_enable = false` (no `aranicy-collector.service` required). `aranicy.service`
orders `After=aranicy-collector.service` so if both are enabled the collector
starts first, and holds `CAP_BPF`/`CAP_PERFMON` for its exec tracepoint.
`aranicy` and its bundled `config/` corpus are `GPL-2.0-or-later`;
`aranicy-collector` is `GPL-2.0-only` (it links `scx_stats` and ships a GPL BPF
object).

`contrib/PKGBUILD` builds both as one split package: `aranicy` lists
`aranicy-collector=$pkgver` as an optional dependency (`optdepends`) for dynamic
nice bias learning. Both packages link the **distro** `libbpf` rather than a
vendored static copy: makepkg's global `lto` option adds `-flto=auto` to
CFLAGS/LDFLAGS, which turns a vendored `libbpf.a` into an LTO archive that the
final `ld.lld` link cannot consume. `libbpf` is therefore a runtime dependency
for both; `cargo`, `clang` and `llvm` are build dependencies for the BPF
objects.

## Install

### From the package (Arch)

```sh
sudo pacman -U aranicy-0.3.0-1-x86_64.pkg.tar.zst \
                aranicy-collector-0.3.0-1-x86_64.pkg.tar.zst   # optional, for dynamic bias
sudo systemctl enable --now aranicy
sudo systemctl enable --now aranicy-collector  # optional, if bias_enable = true
aranicy lint                             # what the daemon loaded
systemctl status aranicy                 # active (running) + the startup log
```

The package ships a default TOML configuration and rule corpus under
`/etc/aranicy/` (`config.toml`, `cgroups.toml`, `types.toml`, `rules.d/`). Put
local overrides in `/etc/aranicy/rules.d/10-local.toml` (preserved across
upgrades), or convert an existing legacy `/etc/ananicy.d/` corpus with:

```sh
aranicy migrate --from /etc/ananicy.d --to /etc/aranicy
```

Legacy `*.rules`/`*.types`/`*.cgroups`/`ananicy.conf` layouts are still
supported via `$ARANICY_CONFDIR` (falling back to `$ANANICY_RS_CONFDIR` and
`$ANANICY_CPP_CONFDIR`).

The packaged documentation is `/usr/share/doc/aranicy/README.md` plus
`docs/*.md` under the same directory (relative links resolve from there).

### From the tree

Generic installer (binary + systemd unit + `/etc/aranicy/` config and rules;
never overwrites existing files; replaces `ananicy-cpp` unless told otherwise):

```sh
./contrib/install.sh                  # build if needed, install, enable --now
./contrib/install.sh --dry-run        # show actions only
./contrib/install.sh --keep-ananicy-cpp --no-enable
./contrib/install.sh --uninstall      # remove binary + unit, keep config
```

Arch packaging: `contrib/PKGBUILD` (or the curated gsa-tree recipe
`packages/stable/aranicy`). After install the daemon lives in systemd like
ananicy-cpp did: `systemctl status aranicy`, `systemctl reload aranicy`
(rules + config reload).

## Documentation

Start at the [documentation index](docs/README.md):

- [Getting Started](docs/getting-started.md) — install, enable services, verify, migrate from `ananicy-cpp`
- [Configuration](docs/configuration.md) — `config.toml`, `types.toml`, `cgroups.toml`, env overrides, reload behavior
- [Writing Rules](docs/writing-rules.md) — match identity, `10-local.toml`, rule fields, testing
- [Dynamic Bias](docs/dynamic-bias.md) — learned nice bias, collector samples, tuning, disabling
- [Troubleshooting](docs/troubleshooting.md) — `lint`, `cpuset`, collector sockets, `probe`
- Reference: [Compatibility](docs/COMPATIBILITY.md), [Benchmarks](docs/BENCHMARKS.md)
- Contributing & scope (source tree): [CONTRIBUTING.md](CONTRIBUTING.md), [SCOPE.md](SCOPE.md)

## License

GPL-2.0-or-later — see [LICENSE](LICENSE).
