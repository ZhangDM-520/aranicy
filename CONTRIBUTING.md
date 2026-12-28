# Contributing to aranicy

Thanks for contributing to `aranicy`. Keep changes focused, measured, and
within the project's [scope](SCOPE.md).

## Workspace layout

The repository contains two separate Cargo workspaces:

| workspace | path | license | edition / MSRV | notes |
|---|---|---|---|---|
| Root daemon | `crates/` | `GPL-2.0-or-later` | edition 2024, MSRV 1.91 | `aranicy-model`, `aranicy-rules`, `aranicy-procname`, `aranicy-wire`, `aranicy-events`, `aranicy-apply`, `aranicy-daemon`; links distro `libbpf` (requires `clang`, `llvm`, and `libbpf`) |
| Collector | `collector/` | `GPL-2.0-only` | MSRV 1.91 | Excluded from root workspace; requires `clang`, `llvm`, and distro `libbpf` |

### License boundary

Never import, copy, or vendor `GPL-2.0-only` code from `collector/` into the
`GPL-2.0-or-later` root workspace (`crates/`). The two processes communicate
strictly over `/run/aranicy/collector-stats.sock` (optional stats collector)
using the wire contract in `aranicy-wire`.

## Running checks

Run the pre-commit gate before submitting changes:

```sh
./tests/gate.sh
```

Do **not** run `cargo fmt` as a gate; it rewrites untouched code outside your
diff.

For targeted iteration:

```sh
cargo test -p <crate>
cargo test -p aranicy-daemon --test replay_gate
cd collector && cargo test && cargo clippy --all-targets
python3 -m unittest discover -s tools/replay-bias -p 'test_*.py'
```

Note that `cargo test` writes test thread names into the live
`/var/lib/aranicy/bias-state` if run in a host environment where it is writable.

## Commit style

Use area-prefixed subjects describing **why** and **how** concisely:

- `fix(rules): ...`
- `perf(collector): ...`
- `docs: ...`

Sign off every commit with the Developer Certificate of Origin (DCO):

```
Signed-off-by: Your Name <you@example.com>
```

## Pull request checklist

- [ ] Bug fixes and features include tests (reproduce defects first).
- [ ] Behavior, configuration, or wire-format changes update
      [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md).
- [ ] Classifier boundary changes keep `replay_gate` green:
      `cargo test -p aranicy-daemon --test replay_gate`.
- [ ] New `Sample` fields update `aranicy-wire`, `collector/src/agg.rs`,
      `UNSIGNED_FIELDS` in `sampler.rs`, and
      `every_contract_field_survives_the_lenient_parse`.
- [ ] New `Config` fields add a `CONFIG_KEYS` row.
- [ ] Version bumps keep `Cargo.toml`, `collector/Cargo.toml`, and
      `contrib/PKGBUILD` in lockstep.
- [ ] `./tests/gate.sh` passes.
