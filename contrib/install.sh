#!/usr/bin/env bash
# install.sh — generic installer for aranicy (binary + systemd unit + config).
#
# Installs aranicy the way ananicy-cpp lives on a system: /usr/bin/aranicy,
# a systemd unit, and /etc/aranicy/ (config.toml, cgroups.toml, types.toml,
# rules.d/). Pre-existing files under /etc/aranicy/ are never overwritten.
# Replaces ananicy-cpp by default (stop+disable); keep it with --keep-ananicy-cpp.
#
# Usage:
#   sudo ./contrib/install.sh [options]
#     --binary <path>      binary to install (default: build or
#                          <repo>/target/release/aranicy)
#     --prefix <dir>       install prefix (default /usr)
#     --no-enable          install but do not enable/start the service
#     --keep-ananicy-cpp   do not stop/disable ananicy-cpp.service
#     --uninstall          remove binary + unit (config and rules are kept)
#     --dry-run            print actions without changing anything
#
# Idempotent: safe to re-run. Pre-existing files under /etc/aranicy/ are
# never overwritten (config and local rules belong to the admin).
set -euo pipefail

ORIG_ARGS=("$@")
PREFIX=/usr
SYSCONFDIR=/etc
ENABLE=1
REPLACE_CPP=1
UNINSTALL=0
DRY=0
BIN_SRC=""

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_ROOT=$(dirname "$SCRIPT_DIR")

log()  { echo "[aranicy-install] $*"; }
run()  { if [ "$DRY" = 1 ]; then log "DRY-RUN: $*"; else log "+ $*"; "$@"; fi; }

# The daemon's cgroup directories are not files this script installed, and the
# `cpu.max` it wrote keeps throttling whatever still runs inside after the
# binary is gone (round-3 ivy-15). The daemon records what it created in
# /var/lib/aranicy/cgroups; move survivors to the root cgroup, then rmdir.
# Same code as contrib/aranicy.install's post_remove (which cannot be sourced).
release_cgroups() (
    mount=${ANANICY_CGROUP_MOUNT:-/sys/fs/cgroup}
    record=${ANANICY_CGROUP_RECORD:-/var/lib/aranicy/cgroups}
    [ -r "$record" ] || return 0
    [ -w "$mount/cgroup.procs" ] || return 0
    left=0
    # The ledger can vanish between the `-r` test above and this redirect;
    # that is "nothing left to do", not an error to abort on (in
    # `install.sh --uninstall` an abort here would skip removing the binary).
    {
    while IFS= read -r name; do
        case "$name" in
            ''|.|..|*/*) continue ;;
        esac
        dir="$mount/$name"
        [ -d "$dir" ] || continue
        if [ -r "$dir/cgroup.procs" ]; then
            # The redirect can fail if the cgroup went away in between; that is
            # the directory-absent case below, not an error to abort on.
            {
                while IFS= read -r pid; do
                    [ -n "$pid" ] || continue
                    # A pid that exited between the read and the write is not a
                    # failure: the directory below is the arbiter.
                    echo "$pid" > "$mount/cgroup.procs" 2>/dev/null || true
                done < "$dir/cgroup.procs"
            } || true
        fi
        rmdir "$dir" 2>/dev/null || true
        if [ -d "$dir" ]; then
            left=1
        fi
    done < "$record"
    } || { [ ! -e "$record" ] || left=1; }
    # Keep the ledger when something is still pinned: a later run can retry,
    # and without the file those directories are unreachable forever.
    if [ "$left" = 0 ]; then
        rm -f "$record" 2>/dev/null || true
    else
        echo "aranicy: cgroup cleanup incomplete; kept $record - a cgroup may still be throttled" >&2 || true
    fi
    return 0
)

usage() { sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'; }

while [ $# -gt 0 ]; do
    case "$1" in
        --binary)           BIN_SRC="$2"; shift 2 ;;
        --prefix)           PREFIX="$2"; shift 2 ;;
        --no-enable)        ENABLE=0; shift ;;
        --keep-ananicy-cpp) REPLACE_CPP=0; shift ;;
        --uninstall)        UNINSTALL=1; shift ;;
        --dry-run)          DRY=1; shift ;;
        -h|--help)          usage; exit 0 ;;
        *) echo "error: unknown argument: $1" >&2; usage >&2; exit 2 ;;
    esac
done

BINDIR="$PREFIX/bin"
UNITDIR="$PREFIX/lib/systemd/system"

# Re-exec as root unless dry-run (which must work unprivileged).
if [ "$(id -u)" -ne 0 ] && [ "$DRY" = 0 ]; then
    log "root required for install; re-executing with sudo"
    exec sudo -n "$0" "${ORIG_ARGS[@]}"
fi

if [ "$UNINSTALL" = 1 ]; then
    log "uninstalling aranicy from $PREFIX (config and rules are kept)"
    run systemctl disable --now aranicy.service 2>/dev/null || true
    if [ "$DRY" = 1 ]; then
        log "DRY-RUN: release cgroups recorded in /var/lib/aranicy/cgroups"
    else
        release_cgroups
    fi
    run rm -f "$BINDIR/aranicy" "$UNITDIR/aranicy.service"
    run systemctl daemon-reload
    log "uninstalled; $SYSCONFDIR/aranicy left untouched"
    exit 0
fi

# --- resolve the binary -----------------------------------------------------
if [ -z "$BIN_SRC" ]; then
    if [ -x "$REPO_ROOT/target/release/aranicy" ]; then
        BIN_SRC="$REPO_ROOT/target/release/aranicy"
    else
        log "no prebuilt binary; building release in $REPO_ROOT"
        ( cd "$REPO_ROOT" && cargo build --release )
        BIN_SRC="$REPO_ROOT/target/release/aranicy"
    fi
fi
[ -x "$BIN_SRC" ] || { echo "error: binary not executable: $BIN_SRC" >&2; exit 1; }
[ -f "$REPO_ROOT/contrib/ananicy.service" ] || { echo "error: contrib/ananicy.service missing" >&2; exit 1; }

log "binary:  $BIN_SRC"
log "target:  $BINDIR/aranicy"
log "unit:    $UNITDIR/aranicy.service"

# --- install ----------------------------------------------------------------
run install -Dm755 "$BIN_SRC" "$BINDIR/aranicy"
run install -Dm644 "$REPO_ROOT/contrib/ananicy.service" "$UNITDIR/ananicy.service"

for f in config.toml cgroups.toml types.toml; do
    if [ -f "$SYSCONFDIR/aranicy/$f" ]; then
        log "keeping existing $SYSCONFDIR/aranicy/$f"
    else
        run install -Dm644 "$REPO_ROOT/config/$f" "$SYSCONFDIR/aranicy/$f"
    fi
done

if [ -d "$REPO_ROOT/config/rules.d" ]; then
    while IFS= read -r src; do
        dst="$SYSCONFDIR/aranicy/${src#"$REPO_ROOT/config/"}"
        if [ -f "$dst" ]; then
            continue
        fi
        run install -Dm644 "$src" "$dst"
    done < <(find "$REPO_ROOT/config/rules.d" -type f | sort)
fi

run systemctl daemon-reload

# --- service transition -----------------------------------------------------
if [ "$REPLACE_CPP" = 1 ] && systemctl list-unit-files ananicy-cpp.service >/dev/null 2>&1; then
    if systemctl is-enabled ananicy-cpp.service >/dev/null 2>&1 \
        || systemctl is-active ananicy-cpp.service >/dev/null 2>&1; then
        log "replacing ananicy-cpp.service (stop + disable)"
        run systemctl disable --now ananicy-cpp.service
    fi
fi

if [ "$ENABLE" = 1 ]; then
    run systemctl enable --now aranicy.service
    if [ "$DRY" = 0 ]; then
        sleep 1
        STATE=$(systemctl is-active aranicy.service 2>/dev/null || true)
        log "aranicy.service: $STATE"
        [ "$STATE" = "active" ] || {
            echo "error: aranicy.service failed to start; see: journalctl -u aranicy" >&2
            exit 1
        }
    fi
else
    log "service installed but not enabled (--no-enable)"
fi

log "done"
