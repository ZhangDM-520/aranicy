# Troubleshooting

Start with the built-in checks before digging into logs:

```sh
aranicy lint
systemctl status aranicy aranicy-collector
journalctl -u aranicy -u aranicy-collector -n 50
```

## `aranicy lint` Failures

`aranicy lint` exits `1` on **any** error or warning. Common causes:

- **Undefined cgroup**: a rule sets `cgroup = "foo"` with no matching
  `[cgroups.foo]` in `/etc/aranicy/cgroups.toml` (or `cgroups.d/*.toml`).
- **Rule with `/` in `name`**: `exe` and `argv[0]` are reduced to a basename,
  so a `name` containing `/` cannot match normally unless paired with a valid
  `name_regex`. Use just the binary name (e.g. `foo`, not `/usr/bin/foo`).
- **Invalid `name_regex`**: regex syntax error; the pattern is warned and
  dropped at load.
- **Unresolvable `cpuset`**: `lint` resolves every `cpuset` against the
  **current host's** topology. An alias like `big-cores` on a uniform CPU, or an
  explicit list outside online CPUs (e.g. `16-31` on a 12-CPU machine), fails
  `lint`.
- **Inert `x3d_mode` or `x3d-*` / `turbo-cores` aliases**: accepted for
  compatibility but warned at load and not applied.
- **Zero rules loaded**: check that `rule_load = true` in `config.toml` and
  that `/etc/aranicy/rules.d/` contains readable `.toml` files (or check
  `ARANICY_CONFDIR` if using a custom directory).

## `cpuset` Denied or Ignored

- Confirm the `cpuset` string resolves on this host by running `aranicy lint`.
- Check that `apply.cpuset = true` in `/etc/aranicy/config.toml`.
- Remember that `turbo-cores`, `x3d-cache`, and `x3d-frequency` are always
  rejected at apply time.
- If a rule previously set `cpuset` and you removed the field, reloading
  deliberately keeps the old affinity (`kept_cpuset=M` in the reload log) since
  there is no safe universal default to restore.

## Collector Stats Socket Down or Reconnecting

`aranicy` handles exec events directly via its own minimal `sched_process_exec`
BPF ringbuf and runs standalone when `bias_enable = false`. When dynamic nice
bias is enabled, it optionally connects to one Unix socket owned by
`aranicy-collectord`:

- `/run/aranicy/collector-stats.sock` (per-task samples for dynamic bias)

If the collector goes down, `aranicy` degrades bias learning and reconnects
with exponential backoff instead of crashing.

Check collector health and permissions:

```sh
systemctl status aranicy-collector
ls -la /run/aranicy/
journalctl -u aranicy -u aranicy-collector -n 50
```

Look for:

- `transport down` in `aranicy`'s journal (collector missing, stopped, or
  serving no compatible `sched_samples` surface).

If the collector is running but you want to verify BPF programs are actually
attached and firing on this kernel, run:

```sh
sudo aranicy-collectord probe
```

`probe` prints sample batches (default 3 iterations at 1 s intervals,
configurable with `--iterations`, `--interval-ms`, and `--rows`) and exits. If
it prints rows, the BPF accounting hooks are working. An empty or missing batch
means the kernel is not emitting the expected accounting tracepoints (or BPF
attachment failed — check `journalctl -u aranicy-collector`).

## `cgroup` Quota Not Applied

If a `CPUQuota` cannot be written immediately at boot (for example, `cpu.max`
returns `EACCES` before the parent cgroup enables the `cpu` controller),
`aranicy` keeps the directory, still moves matching processes into it, and
retries every 5 seconds.

Inspect both the declared quota and live kernel state:

```sh
aranicy dump cgroups
```

Look for `"cpu_quota_applied": false` or `"cpu_max": "max 100000"`.

## Reload Refused or Restart-Only Keys

- `aranicy --reload` requires root and verifies the pidfile is still locked by
  a running `aranicy` process before sending `SIGHUP`. If it refuses, check
  `sudo` and `systemctl status aranicy`.
- If the journal logs `restart-only keys ignored: ...`, one or more keys such
  as `loglevel`, `bias_enable`, `bias_cadence_ms`, `bias_state_path`,
  `bias_collector_socket`, `collector_events_socket`, or `collector_wait_ms`
  changed. Run:

  ```sh
  sudo systemctl restart aranicy
  ```

## Bias History Not Updating

- Confirm `bias.enable = true` in `/etc/aranicy/config.toml`.
- Verify `sudo aranicy-collectord probe` prints rows.
- Remember `aranicy dump bias` reads the on-disk snapshot at
  `/var/lib/aranicy/bias-state`, which is debounced and may lag live state by
  up to ~60 seconds.
- Check whether the process `comm` matches `bias.protect` or its rule sets
  `bias = false`.
