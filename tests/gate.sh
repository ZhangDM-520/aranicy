#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
(cd collector && cargo test && cargo clippy --all-targets -- -D warnings)
python3 -m unittest discover -s tools/replay-bias -p 'test_*.py'
env -u ARANICY_CONF -u ANANICY_RS_CONFDIR -u ANANICY_RS_CONF -u ANANICY_CPP_CONFDIR -u ANANICY_CPP_CONF \
    ARANICY_CONFDIR="$PWD/config" cargo run --quiet -p aranicy-daemon -- lint
bash -n contrib/install.sh contrib/aranicy.install contrib/aranicy-collector.install
./contrib/install.sh --dry-run --binary target/debug/aranicy >/dev/null
if command -v makepkg >/dev/null 2>&1; then
    (cd contrib && makepkg --printsrcinfo >/dev/null)
fi
