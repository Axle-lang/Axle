#!/usr/bin/env bash
# R-06 — the OS-specific seams compile for every supported target.
#
# `axle_runtime` and `axle_stdlib` carry every `#[cfg(windows)]` / `#[cfg(unix)]`
# branch in the workspace. A branch is only compiled on the platform it names,
# so a Windows arm broken on a Linux machine is broken silently until somebody
# builds for Windows — which is what a cross `cargo check` is for.
#
# # Why this one refuses to skip quietly
#
# It cannot answer from a parse: it runs the compiler at a target, so it needs
# that target's std installed. The honest shapes are therefore three, not two —
# *passed*, *failed*, and *could not be asked here* — and the third must never
# be spelled like the first.
#
# `AXLE_GATE_STRICT=1` — which CI sets for the whole `check_*.sh` suite — turns
# every skip into a failure: on a machine that is supposed to be able to ask the
# question, not being able to IS the finding. Without it a developer tree says
# SKIPPED and exits 0, because installing a cross target is not a precondition
# for touching this repository.

set -euo pipefail
# The repository root — two levels up from `tools/watchdogs/`, and the
# directory `.cargo/config.toml` is read from below. `cargo` itself walks up to
# find both the workspace and that config, which is what let a `cd` landing in
# `tools/` go unnoticed.
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

HOST="$(rustc -vV | sed -n 's/^host: //p')"

# 1 when a skip must be reported as a failure — see the header. Defined before
# the first skip it decides, because a `$(…)` naming a function bash has not
# read yet is a `command not found` under `set -e`, which would spell the third
# outcome as neither pass nor failure.
strict_exit() {
    if [ "${AXLE_GATE_STRICT:-0}" = "1" ]; then echo 1; else echo 0; fi
}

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
        exit "$(strict_exit)"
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
MISSING=()

for TARGET in x86_64-pc-windows-gnu x86_64-unknown-linux-gnu; do
    # The host's own target is covered by every ordinary build; asking
    # cargo to "cross" to it would only re-run what CI already ran.
    if [ "${HOST}" = "${TARGET}" ]; then
        continue
    fi
    if ! rustup target list --installed 2>/dev/null | grep -q "^${TARGET}$"; then
        echo "check_platform_cross: SKIPPED ${TARGET} — rustup target not installed"
        MISSING+=("${TARGET}")
        continue
    fi
    # Library + tests for the runtime; library only for the stdlib (see header).
    "${CARGO[@]}" check -p axle_runtime --target "${TARGET}" --all-targets --quiet 2>&1 | tail -5
    "${CARGO[@]}" check -p axle_stdlib  --target "${TARGET}" --quiet 2>&1 | tail -5
    CHECKED+=("${TARGET}")
done

if [ ${#CHECKED[@]} -eq 0 ]; then
    echo "check_platform_cross: SKIPPED — no cross target installed"
    if [ "${AXLE_GATE_STRICT:-0}" = "1" ]; then
        echo
        echo "Under AXLE_GATE_STRICT this is a failure: the OS-specific arms of"
        echo "axle_runtime and axle_stdlib were compiled for no target but this"
        echo "host, so every #[cfg] branch naming another one is unread. Install"
        echo "the target (rustup target add x86_64-pc-windows-gnu) or drop the"
        echo "strict flag on a tree that is not expected to answer."
    fi
    exit "$(strict_exit)"
fi
if [ ${#MISSING[@]} -gt 0 ] && [ "${AXLE_GATE_STRICT:-0}" = "1" ]; then
    echo "check_platform_cross: ${MISSING[*]} was skipped and this run is strict"
    exit 1
fi
echo "check_platform_cross: OK (axle_runtime + axle_stdlib compile for ${CHECKED[*]})"
