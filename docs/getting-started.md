# Getting Started

This guide covers installing `aranicy` and its companion BPF collector
`aranicy-collector`, starting the service, verifying the loaded corpus, and
migrating from `ananicy-cpp`.

## Prerequisites

- Linux kernel with `CONFIG_BPF_SYSCALL` and tracepoint support (optional
  `sched_ext` for scheduler-specific experiments; core tracepoints work on every
  scheduler, including plain EEVDF).
- `systemd` (recommended service manager).
- Runtime dependency: distro `libbpf` (for both `aranicy` and `aranicy-collector`).
- Build dependencies (if building from source): `cargo`, `clang`, `llvm`,
  `libbpf`, `pkgconf`.

## Install

### Arch Linux (Split Package)

`aranicy` and `aranicy-collector` are built as a split package from
`contrib/PKGBUILD`. `aranicy` runs standalone for rule application and lists
`aranicy-collector=$pkgver` as an optional dependency (`optdepends`) for
dynamic nice bias learning. Build from a local Git clone containing the
release tag. The recipe packages the tagged source tree.

```sh
git clone --branch 1.0.1 https://github.com/Genarch-project/aranicy.git
cd aranicy/contrib
makepkg -si
```

Or install prebuilt package archives:

```sh
sudo pacman -U aranicy-1.0.1-1-x86_64.pkg.tar.zst \
                aranicy-collector-1.0.1-1-x86_64.pkg.tar.zst   # optional, for dynamic bias
```

The package provides and conflicts with `ananicy-cpp`, and installs the
default TOML corpus under `/etc/aranicy/`.

### Generic Installer (`contrib/install.sh`)

From the repository root, `contrib/install.sh` builds if needed, installs the
binary, systemd unit, and default `/etc/aranicy/` configuration without
overwriting existing files, and replaces `ananicy-cpp` unless told otherwise:

```sh
sudo ./contrib/install.sh                  # build if needed, install, enable --now
sudo ./contrib/install.sh --dry-run        # show actions without changing anything
sudo ./contrib/install.sh --keep-ananicy-cpp --no-enable
sudo ./contrib/install.sh --uninstall      # remove binary + unit, keep config
```

### Build from Source

`aranicy` and `aranicy-collectord` live in separate Cargo workspaces:

```sh
cargo build --release
( cd collector && cargo build --release )
```

To run the daemon manually (root required):

```sh
sudo ./target/release/aranicy start
```

## Enable and Start

Enable and start `aranicy.service`. It runs standalone for rule application
using its own minimal `sched_process_exec` BPF ringbuf.

```sh
sudo systemctl enable --now aranicy
systemctl status aranicy
```

If you want dynamic nice bias (`bias_enable = true`), also enable the optional
stats-only collector:

```sh
sudo systemctl enable --now aranicy-collector
systemctl status aranicy-collector
```

`aranicy.service` orders `After=aranicy-collector.service` so if both are
enabled the collector starts first, and sets `Conflicts=ananicy-cpp.service`
for drop-in cutover.

## Verify the Installation

Validate the configuration, rule corpus, cgroups, and host `cpuset` resolution:

```sh
aranicy lint
```

`aranicy lint` exits `0` when the corpus is clean and `1` on any error or
warning (for example, an undefined cgroup, a rule that can never match, or a
`cpuset` alias that does not resolve on this host).

Inspect what the daemon loads (works unprivileged):

```sh
aranicy dump rules
aranicy dump types
aranicy dump cgroups
aranicy dump bias
```

To test which rule would match a specific process name:

```sh
aranicy match-test firefox
```

## Migrate from `ananicy-cpp`

If you have an existing legacy corpus under `/etc/ananicy.d`, convert it to
the native TOML layout under `/etc/aranicy`:

```sh
# Preview what would be written without modifying anything:
aranicy migrate --from /etc/ananicy.d --to /etc/aranicy --dry-run

# Perform the migration:
sudo aranicy migrate --from /etc/ananicy.d --to /etc/aranicy
```

Pass `--force` to allow overwriting existing files in `--to`. After migrating,
run `aranicy lint` to catch any warnings or invalid entries before reloading or
restarting.

## Next Steps

- Adjust daemon, apply, collector, or bias settings in [Configuration](configuration.md).
- Add local overrides in `/etc/aranicy/rules.d/10-local.toml` — see [Writing Rules](writing-rules.md).
- Learn how the optional learned nice bias works in [Dynamic Bias](dynamic-bias.md).
