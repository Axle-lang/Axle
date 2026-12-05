#!/usr/bin/env bash
# R-06 — the OS-specific seams compile for every supported target.
#
# `axle_runtime` and `axle_stdlib` carry every `#[cfg(windows)]` / `#[cfg(unix)]`
# branch in the workspace. A branch is only compiled on the platform it names,
# so a Windows arm broken on a Linux machine is broken silently until somebody
# builds for Windows — which is what a cross `cargo check` is for.
#
# The arm set spans two architectures, not one: `concurrency/stack/switch/`
# holds hand-written context-switch routines, one per calling convention, and
# an AArch64 routine that no build ever compiles is a routine whose assembler
# is unread. Both AArch64 targets are therefore asked about here.
#
# The same cross build is the one place a build script's *output* is seen for
# a target other than the host: `stdlib.bc` and `runtime.bc` are compiled by
# build scripts running on the host, and the gate reads each blob's triple back
# to hold that they were compiled for `--target`, not for the machine running
# the script.
#
# # What this gate does and does not earn
#
# A cross `cargo check` reads the `#[cfg]` branches of a target and compiles
# them; it does not link and it does not run. So for an architecture other than
# the host's this answers "the code compiles for that ABI", never "the
# registers are saved correctly" — and the second question is the one a
# hand-written switch raises. Running the switch's round-trip test on AArch64
# needs an emulator (qemu-aarch64) or that hardware, neither of which is a
# precondition for touching this repository. The arm is written to the same
# standard as the host's either way; what is missing here is the ability to
# *run* it, and the honest report is the third outcome below, not a green line.
#
# Apple targets are absent for the same reason and one more: `aarch64-apple-darwin`
# is AAPCS64 like its Linux sibling, so its routine is the same file, but no
# cross build reaches it without the SDK. It is covered to the extent that the
# AAPCS64 arm compiles at all — the register set, not the `#[cfg]`.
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
#
# # Why the skip probe asks the pinned toolchain
#
# `rustup target list --installed` with no `--toolchain` answers for rustup's
# DEFAULT toolchain, while this repository's build runs on the one
# `rust-toolchain.toml` pins (or on the `+…` the recipe above puts in `CARGO`).
# A target installed for one and absent for the other makes the probe say
# "installed", cargo fail E0463 ("can't find crate for `core`"), and the gate
# report a machine's missing std as a code regression — the third state
# written as the second. The probe therefore names the toolchain the loop's
# cargo will use.
#
# # The fixture pair
#
# The gate reads no tree, so its reject/accept pair is not a pair of trees: a
# `rustup` shim on `PATH` (`fixtures/platform_cross/bin`) answers the DEFAULT
# toolchain with every cross target "installed" and the pinned one with none.
# A gate that probes the default proceeds to a `cargo` shim that answers E0463
# and reports red; one that probes the pinned toolchain reads MISSING and exits
# 0 in non-strict mode. `tools/watchdogs/test_watchdogs.sh` runs it.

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
# Read rather than restated, the same way `tools/scripts/build-libs.sh` reads them: a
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
# nightly-only. The nightly is the one `tools/scripts/build-libs.sh` already requires,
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
    # Read through a here-string, never a pipe into `grep -q`: under `pipefail`
    # a producer still writing when grep has left takes SIGPIPE, and the test
    # answers the wrong way.
    installed_toolchains="$(rustup toolchain list 2>/dev/null)"
    if ! grep -q "^${TOOLCHAIN}" <<<"${installed_toolchains}"; then
        echo "check_platform_cross: SKIPPED — ${HOST} sets rustflags that only"
        echo "  -Zhost-config carries to host build scripts, and ${TOOLCHAIN} is"
        echo "  not installed. Install it (tools/scripts/build-libs.sh needs it too)."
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
WRONG_BLOBS=()

# The toolchain the loop's cargo invokes: the `+toolchain` in CARGO when the
# recipe above pinned one, otherwise the toolchain `rust-toolchain.toml` makes
# cargo resolve — never rustup's default when that is a different toolchain.
build_toolchain() {
    local arg
    for arg in "${CARGO[@]}"; do
        case "$arg" in
            +*)
                printf '%s\n' "${arg#+}"
                return 0
                ;;
        esac
    done
    { rustup show active-toolchain 2>/dev/null || true; } | awk 'NR == 1 { print $1 }'
}

# The cross targets installed for that toolchain, one per line. Empty when the
# toolchain cannot be named or asked — the caller reports the third outcome
# rather than treating "unknown" as "present".
toolchain_targets() {
    local toolchain
    toolchain="$(build_toolchain)" || return 0
    [ -n "${toolchain}" ] || return 0
    rustup target list --installed --toolchain "${toolchain}" 2>/dev/null
}

INSTALLED_TARGETS="$(toolchain_targets)" || true
if [ -z "${INSTALLED_TARGETS}" ]; then
    echo "check_platform_cross: SKIPPED — the installed targets of the toolchain"
    echo "  this build uses could not be read (rust-toolchain.toml pins"
    echo "  '$(awk -F'"' '/^channel/ { print $2 }' rust-toolchain.toml 2>/dev/null)')."
    exit "$(strict_exit)"
fi

# The Axle triple a cargo target's blobs must carry: the target's own arch and
# OS, spelled as `axle_common::target::triple_for` spells them — the mapping
# `Platform::from_rust_target_os` makes, so `x86_64-pc-windows-gnu` expects the
# msvc triple, the only Windows one the compiler emits.
expected_blob_triple() {
    local arch="${1%%-*}"
    case "$1" in
        *-windows-*) echo "${arch}-pc-windows-msvc" ;;
        *-apple-*) echo "${arch}-apple-darwin" ;;
        *) echo "${arch}-unknown-linux-gnu" ;;
    esac
}

# `stdlib.bc` and `runtime.bc` are compiled by a build script, which runs on
# the host. A blob compiled for that host instead of `--target` is embedded in
# a compiler that names another triple, and every program it builds folds a
# foreign layout and the host's `@target(…)` selection in. The blob's triple is
# read where the build script wrote it, the `out_dir` cargo reports for it.
check_blob_triple() {
    local target="$1" package="$2" blob="$3" out_dir triple want
    out_dir="$("${CARGO[@]}" check -p "${package}" --target "${target}" \
        --message-format=json --quiet 2>/dev/null \
        | grep '"reason":"build-script-executed"' | grep "${package}" \
        | sed -n 's/.*"out_dir":"\([^"]*\)".*/\1/p' | sed 's#\\\\#/#g' | tail -1)"
    want="$(expected_blob_triple "${target}")"
    triple="$({ grep -a -o -m1 -E '(x86_64|aarch64)-(pc-windows-msvc|apple-darwin|unknown-linux-gnu)' \
        "${out_dir}/${blob}" 2>/dev/null || true; } | head -1)"
    if [ "${triple}" != "${want}" ]; then
        WRONG_BLOBS+=("${package} ${blob} for ${target}: '${triple:-unreadable}', want '${want}'")
    fi
}

for TARGET in x86_64-pc-windows-gnu x86_64-unknown-linux-gnu \
              aarch64-unknown-linux-gnu aarch64-pc-windows-msvc; do
    # The host's own target is covered by every ordinary build; asking
    # cargo to "cross" to it would only re-run what CI already ran.
    if [ "${HOST}" = "${TARGET}" ]; then
        continue
    fi
    if ! grep -qx "${TARGET}" <<<"${INSTALLED_TARGETS}"; then
        echo "check_platform_cross: SKIPPED ${TARGET} — rustup target not installed"
        echo "  for the toolchain this build uses, not rustup's default"
        MISSING+=("${TARGET}")
        continue
    fi
    # Library + tests for the runtime; library only for the stdlib (see header).
    "${CARGO[@]}" check -p axle_runtime --target "${TARGET}" --all-targets --quiet 2>&1 | tail -5
    "${CARGO[@]}" check -p axle_stdlib  --target "${TARGET}" --quiet 2>&1 | tail -5
    check_blob_triple "${TARGET}" axle_runtime runtime.bc
    check_blob_triple "${TARGET}" axle_stdlib stdlib.bc
    CHECKED+=("${TARGET}")
done

if [ ${#WRONG_BLOBS[@]} -gt 0 ]; then
    echo "check_platform_cross: a bitcode blob was compiled for another target"
    for w in "${WRONG_BLOBS[@]}"; do
        echo "  - ${w}"
    done
    echo "A build script compiling a blob must hand the Compiler and sema the"
    echo "target cargo builds the crate for (CARGO_CFG_TARGET_OS/_ARCH), never"
    echo "the host it runs on."
    exit 1
fi

if [ ${#CHECKED[@]} -eq 0 ]; then
    echo "check_platform_cross: SKIPPED — no cross target installed"
    if [ "${AXLE_GATE_STRICT:-0}" = "1" ]; then
        echo
        echo "Under AXLE_GATE_STRICT this is a failure: the OS-specific arms of"
        echo "axle_runtime and axle_stdlib were compiled for no target but this"
        echo "host, so every #[cfg] branch naming another one is unread. Install"
        echo "the targets — rustup target add x86_64-pc-windows-gnu \\"
        echo "  aarch64-unknown-linux-gnu aarch64-pc-windows-msvc"
        echo "— or drop the strict flag on a tree that is not expected to answer."
    fi
    exit "$(strict_exit)"
fi
if [ ${#MISSING[@]} -gt 0 ] && [ "${AXLE_GATE_STRICT:-0}" = "1" ]; then
    echo "check_platform_cross: ${MISSING[*]} was skipped and this run is strict"
    exit 1
fi
echo "check_platform_cross: OK (axle_runtime + axle_stdlib compile for ${CHECKED[*]})"
