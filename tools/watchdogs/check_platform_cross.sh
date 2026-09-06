#!/usr/bin/env bash
# The platform-bearing crates must COMPILE for the platform you are not on.
#
# `axle_runtime` (threads, allocator, event loop, reactor park) and
# `axle_stdlib` (async IO natives, process, ffi) keep every OS specific
# behind a single seam —
# `os_thread`'s two `sys` blocks, `global_alloc`'s aligned pair,
# `net/async_io_sys.rs`, `io_poller`'s add_raw/modify_raw/delete_raw trio.
# A unix-only import outside such a seam breaks the other platform
# silently until someone cross-builds, and a Windows-only one breaks it
# just as silently in the other direction.
#
# Both directions, deliberately: a gate that only cross-checked Windows
# left every unix seam uncompiled on a Windows host, which is the half
# that had no gate at all — and the half that was broken (`pthread_create`
# takes a *safe* `extern "C"` pointer, and the seam handed it an
# `unsafe fn`).
#
# `axle_tls` is deliberately NOT here: `ring`'s build script compiles C and
# assembly, so cross-checking it needs a cross `cc` and not just the
# target's rust-std. Its platform surface is `std::net` and `std::io`,
# which carry no `cfg` of their own; CI's real cross *build* covers it.
#
# `axle_runtime` is checked with `--all-targets`, because its test modules are
# half its platform surface. Without it this gate compiled the library and
# nothing else, so every `#[cfg(windows)]` test in `fs_shims` was code no
# machine ever built: three `.is_none()` calls on a `Result` sat in
# `sys_windows/wide.rs` while the gate reported OK, and `cargo test` on a
# Windows host did not compile. Green because blind, not because clean — the
# same failure `check_no_burst_builder` was paid for, in the other direction.
#
# `axle_stdlib` is checked without it, and that is a bound rather than an
# oversight: its dev-dependencies pull `inkwell`, so `--all-targets` would
# want a cross `cc` for LLVM — the very thing this gate stays clear of, and
# the reason `axle_tls` is left out entirely. Its `#[cfg]` surface therefore
# has the library half gated here and the test half only on a real host.
#
# `cargo check` needs only the target's rust-std (no linker):
#   rustup target add x86_64-pc-windows-gnu
#   rustup target add x86_64-unknown-linux-gnu
# Skips a target loudly (exit 0) when it isn't installed so local
# environments without it don't hard-fail; CI installs both.
set -euo pipefail
# The repository root — two levels up from `tools/watchdogs/`, and the
# directory `.cargo/config.toml` is read from below. `cargo` itself walks up to
# find both the workspace and that config, which is what let a `cd` landing in
# `tools/` go unnoticed.
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

HOST="$(rustc -vV | sed -n 's/^host: //p')"

# The host flags `.cargo/config.toml` sets for the host triple, as a word list.
#
# Read rather than restated, the same way `tools/build-libs.sh` reads them: a
# second copy of `+crt-static` and the SDK `-L` paths would be a copy free to
# disagree with the one the ordinary build uses.
config_rustflags_for() {
    sed -n "/^\[target\.\"\?$1\"\?\]/,/^\[/p" .cargo/config.toml 2>/dev/null \
        | sed -n '/rustflags *= *\[/,/^]/p' \
        | { grep -oE '"[^"]*"' || true; } | tr -d '"'
}

# `--target` stops `[target.<host>]` from reaching **host** units, and this
# repository's host build scripts are the whole compiler: `axle_runtime`'s
# build script links `llvm-sys`, whose LLVM 21 archives are `/MT`, while the
# LLD shim beside it compiles `/MD` once `+crt-static` is gone. The link then
# fails on `/failifmismatch` before a single line of the crate under test is
# read — so on such a host this gate compiled nothing at all and said so only
# in a wall of linker output.
#
# `-Zhost-config` is what puts those flags back on host units, and it is
# nightly-only. The nightly is the one `tools/build-libs.sh` already requires,
# so the prerequisite is the repository's, not this gate's. A host whose
# config sets no rustflags — every Linux CI runner — takes the plain path and
# nothing about this gate changes there.
CARGO=(cargo)
HOST_FLAGS=()
while IFS= read -r flag; do
    [ -n "$flag" ] && HOST_FLAGS+=("$flag")
done <<EOF
$(config_rustflags_for "$HOST")
EOF

if [ ${#HOST_FLAGS[@]} -gt 0 ]; then
    TOOLCHAIN="${AXLE_LIBS_TOOLCHAIN:-nightly-2026-01-15}"
    if ! rustup toolchain list 2>/dev/null | grep -q "^${TOOLCHAIN}"; then
        echo "check_platform_cross: SKIPPED — ${HOST} sets rustflags that only"
        echo "  -Zhost-config carries to host build scripts, and ${TOOLCHAIN} is"
        echo "  not installed. Install it (tools/build-libs.sh needs it too)."
        exit 0
    fi
    QUOTED=""
    for f in "${HOST_FLAGS[@]}"; do
        QUOTED="${QUOTED:+${QUOTED},}\"${f}\""
    done
    CARGO=(cargo "+${TOOLCHAIN}" -Ztarget-applies-to-host -Zhost-config
        --config "host.rustflags=[${QUOTED}]"
        --config "target-applies-to-host=false")
fi

CHECKED=()

for TARGET in x86_64-pc-windows-gnu x86_64-unknown-linux-gnu; do
    # The host's own target is covered by every ordinary build; asking
    # cargo to "cross" to it would only re-run what CI already ran.
    if [ "${HOST}" = "${TARGET}" ]; then
        continue
    fi
    if ! rustup target list --installed 2>/dev/null | grep -q "^${TARGET}$"; then
        echo "check_platform_cross: SKIPPED ${TARGET} — rustup target not installed"
        continue
    fi
    # Library + tests for the runtime; library only for the stdlib (see header).
    "${CARGO[@]}" check -p axle_runtime --target "${TARGET}" --all-targets --quiet 2>&1 | tail -5
    "${CARGO[@]}" check -p axle_stdlib  --target "${TARGET}" --quiet 2>&1 | tail -5
    CHECKED+=("${TARGET}")
done

if [ ${#CHECKED[@]} -eq 0 ]; then
    echo "check_platform_cross: SKIPPED — no cross target installed"
    exit 0
fi
echo "check_platform_cross: OK (axle_runtime + axle_stdlib compile for ${CHECKED[*]})"
