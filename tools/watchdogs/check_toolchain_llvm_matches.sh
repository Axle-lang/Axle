#!/usr/bin/env bash
# The two toolchains and the linked LLVM agree on a major version.
#
# The repository builds with two Rust toolchains: the `rust-toolchain.toml`
# pin compiles the compiler, and the dated nightly in `tools/scripts/build-libs.sh`
# compiles the four staticlibs, because `-Zbuild-std` — which is what strips
# the panic reporter out of `std` — is nightly-only.
#
# They must carry the LLVM major that `axle_codegen` links (`inkwell`'s
# `llvmNN-1` feature), because the staticlibs' archives carry LTO bitcode and
# the final link reads it. LLVM refuses bitcode from a newer producer:
#
#   error: Unknown attribute kind (105)
#          (Producer: 'LLVM22.1.6-rust-1.98.0-nightly'  Reader: 'LLVM 21.1.8')
#
# **Why this is a gate and not a comment.** A mismatch breaks nothing a test
# would notice. The archives still link — they carry native COFF beside the
# bitcode, and that is what a non-LTO link consumes — so the build stays
# green, the corpus stays green, and the only casualty is the cross-language
# LTO, which silently stops inlining the runtime into user code. The failure
# mode is a performance regression nobody attributes, months later.
#
# The nightly is dated for the same reason. An undated `nightly` moves on its
# own: the day rustc's LLVM passes the linked major, this gate is what says so
# instead of the optimiser quietly giving up.
set -euo pipefail
# The tree to read: the repository by default, a fixture when the harness
# names one — the same `${1:-$(pwd)}` shape the other gates take.
ROOT="${1:-$(pwd)}"
cd "$ROOT"

GATE="check_toolchain_llvm_matches"
fail() { echo "${GATE}: $*" >&2; exit 1; }

# The major `axle_codegen` links, read from inkwell's feature — the one place
# the LLVM version is declared for the compiler side.
LINKED="$(grep -oE '"llvm[0-9]+-1"' Cargo.toml | head -1 | grep -oE '[0-9]+' | head -1)"
[ -n "$LINKED" ] || fail "no inkwell llvmNN-1 feature found in Cargo.toml"

# The pin, and the nightly the staticlib recipe names.
PIN="$(grep -oE '^channel = "[^"]+"' rust-toolchain.toml | cut -d'"' -f2)"
[ -n "$PIN" ] || fail "no channel in rust-toolchain.toml"

NIGHTLY="$(grep -oE 'AXLE_LIBS_TOOLCHAIN:-[^}"]+' tools/scripts/build-libs.sh | head -1 | sed 's/^AXLE_LIBS_TOOLCHAIN:-//')"
[ -n "$NIGHTLY" ] || fail "no default toolchain in tools/scripts/build-libs.sh"

case "$NIGHTLY" in
nightly-[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]) ;;
*) fail "the staticlib toolchain must be a DATED nightly (got '$NIGHTLY') — an undated one moves, and its LLVM will pass $LINKED without warning" ;;
esac

# Every other place that names the staticlib nightly must name the same one.
# The CI image bakes it as an ARG and the fuzz jobs select it by name, so a
# bump in one place and not the others gives a build that is green and no
# longer the one this gate checked. Absent files are skipped: the gate also
# runs over fixtures, which carry only what they exercise.
for named_in in docker/Dockerfile .github/workflows/fuzz.yml; do
    [ -f "$named_in" ] || continue
    grep -qE "nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}" "$named_in" || continue
    grep -q "$NIGHTLY" "$named_in" || fail "$named_in names a different nightly than tools/scripts/build-libs.sh ($NIGHTLY) — the archives would be built by one toolchain and the image would carry another"
done

# `rustc --version --verbose` prints `LLVM version: <major>.<minor>.<patch>`.
llvm_major_of() {
    rustc "+$1" --version --verbose 2>/dev/null | grep -oE '^LLVM version: [0-9]+' | grep -oE '[0-9]+$'
}

# The rules above need no toolchain installed and always run. This one asks
# `rustc`, which a contributor building only the compiler may not have for both
# channels — so an absent toolchain is *not* read as agreement.
#
# **A verdict that flips on what happens to be installed cannot be asserted
# on.** Skipping quietly makes the central check vacuous on a machine missing a
# channel. `AXLE_GATE_STRICT` is what CI sets: there, being unable to compare is
# itself the failure, because that is the place whose whole job is to have
# checked.
#
# It does not extend to a fixture. A fixture's toolchain names are inventions —
# no machine will ever have the dated nightly `good_matched` writes — so under
# strictness an accept-fixture asserting a `rustc` lookup can never pass. The
# harness therefore runs that one case unstrict, and the reject fixtures each
# fail on their own textual grounds (an undated nightly, a declared LLVM major
# that differs, an image ARG naming another nightly) with strictness left on.
STRICT="${AXLE_GATE_STRICT:-0}"
checked=0
for tc in "$PIN" "$NIGHTLY"; do
    got="$(llvm_major_of "$tc" || true)"
    if [ -z "$got" ]; then
        if [ "$STRICT" = "1" ]; then
            fail "$tc is not installed, so its LLVM major could not be compared with the linked $LINKED — under AXLE_GATE_STRICT an unchecked toolchain is a failure, not agreement"
        fi
        echo "${GATE}: $tc not installed — LLVM major NOT compared"
        continue
    fi
    [ "$got" = "$LINKED" ] || fail "$tc bundles LLVM $got but axle_codegen links LLVM $LINKED — the staticlibs' bitcode would be unreadable by the final link, and cross-language LTO would stop silently"
    echo "${GATE}: $tc -> LLVM $got (linked: $LINKED) OK"
    checked=$((checked + 1))
done

if [ "$checked" -eq 0 ]; then
    echo "${GATE}: no toolchain answered — the LLVM comparison did not run"
fi
