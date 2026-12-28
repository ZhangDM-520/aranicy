# aranicy Documentation

Welcome to the aranicy documentation. Pick the guide that matches what you are
trying to do.

## Guides

| Goal | Guide |
|---|---|
| Install aranicy, enable the service, verify it runs, or migrate from `ananicy-cpp` | [Getting Started](getting-started.md) |
| Edit `config.toml`, `types.toml`, `cgroups.toml`, use env overrides, and reload live | [Configuration](configuration.md) |
| Understand match identity, override shipped rules in `10-local.toml`, and test rules | [Writing Rules](writing-rules.md) |
| Understand, tune, inspect, or disable learned nice bias | [Dynamic Bias](dynamic-bias.md) |
| Diagnose `aranicy lint` errors, `cpuset` denials, or collector socket issues | [Troubleshooting](troubleshooting.md) |

## Reference

| Document | Contents |
|---|---|
| [Compatibility Contract](COMPATIBILITY.md) | Exact rule/config schema, reload liveness, trust model, and superset behavior |
| [Benchmarks](BENCHMARKS.md) | Measurement protocol, baseline comparisons, and performance budget |
| `contrib/PKGBUILD` | Arch split package recipe (`aranicy` + `aranicy-collector`) |
| `collector/README.md` | Standalone collector overview and socket layout |

## Project Documents

When browsing the source repository, see also:

- [README](../README.md) — project overview, status, and quick start
- [CONTRIBUTING.md](../CONTRIBUTING.md) — contribution guidelines
- [SCOPE.md](../SCOPE.md) — project scope and boundaries
