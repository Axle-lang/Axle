#!/usr/bin/env bash
# The platform-bearing crates (runtime: event loop, reactor park;
# stdlib: async IO natives, process, ffi) must COMPILE for Windows —
# every OS specific lives behind a single seam (`net/async_io_sys.rs`,
# `io_poller`'s add_raw/modify_raw/delete_raw trio, …) and a unix-only
# import outside it breaks the other platform silently until someone
# cross-builds.
#
# `cargo check` needs only the target's rust-std (no linker):
#   rustup target add x86_64-pc-windows-gnu
# Skips loudly (exit 0) when the target isn't installed so local
# environments without it don't hard-fail; CI installs it.
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET=x86_64-pc-windows-gnu
if ! rustup target list --installed 2>/dev/null | grep -q "^${TARGET}$"; then
    echo "check_windows_cross: SKIPPED — rustup target ${TARGET} not installed"
    exit 0
fi

cargo check -p axle_runtime -p axle_stdlib --target "${TARGET}" --quiet 2>&1 | tail -5
echo "check_windows_cross: OK (axle_runtime + axle_stdlib compile for ${TARGET})"
