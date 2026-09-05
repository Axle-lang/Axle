#!/usr/bin/env bash
# The two toolchains and the linked LLVM agree on a major version.
#
# The repository builds with two Rust toolchains: the `rust-toolchain.toml`
# pin compiles the compiler, and the dated nightly in `tools/build-libs.sh`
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

fail() { echo "check_toolchain_llvm_matches: $*" >&2; exit 1; }

# The major `axle_codegen` links, read from inkwell's feature — the one place
# the LLVM version is declared for the compiler side.
LINKED="$(grep -oE '"llvm[0-9]+-1"' Cargo.toml | head -1 | grep -oE '[0-9]+' | head -1)"
[ -n "$LINKED" ] || fail "no inkwell llvmNN-1 feature found in Cargo.toml"

# The pin, and the nightly the staticlib recipe names.
PIN="$(grep -oE '^channel = "[^"]+"' rust-toolchain.toml | cut -d'"' -f2)"
[ -n "$PIN" ] || fail "no channel in rust-toolchain.toml"

NIGHTLY="$(grep -oE 'AXLE_LIBS_TOOLCHAIN:-[^}"]+' tools/build-libs.sh | head -1 | sed 's/^AXLE_LIBS_TOOLCHAIN:-//')"
[ -n "$NIGHTLY" ] || fail "no default toolchain in tools/build-libs.sh"

case "$NIGHTLY" in
nightly-[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]) ;;
*) fail "the staticlib toolchain must be a DATED nightly (got '$NIGHTLY') — an undated one moves, and its LLVM will pass $LINKED without warning" ;;
esac

# Every other place that names the staticlib nightly must name the same one.
# The CI image bakes it as an ARG and the fuzz jobs select it by name, so a
# bump in one place and not the others gives a build that is green and no
# longer the one this gate checked. Absent files are skipped: the gate also
# runs over fixtures, which carry only what they exercise.
for named_in in .gitlab/docker/Dockerfile .gitlab/ci/fuzz.yml; do
    [ -f "$named_in" ] || continue
    grep -qE "nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}" "$named_in" || continue
    grep -q "$NIGHTLY" "$named_in" || fail "$named_in names a different nightly than tools/build-libs.sh ($NIGHTLY) — the archives would be built by one toolchain and the image would carry another"
done

# `rustc --version --verbose` prints `LLVM version: <major>.<minor>.<patch>`.
llvm_major_of() {
    rustc "+$1" --version --verbose 2>/dev/null | grep -oE '^LLVM version: [0-9]+' | grep -oE '[0-9]+$'
}

for tc in "$PIN" "$NIGHTLY"; do
    got="$(llvm_major_of "$tc" || true)"
    if [ -z "$got" ]; then
        # Not installed is not a mismatch: CI installs both, a contributor
        # building only the compiler has one. Say so and move on.
        echo "check_toolchain_llvm_matches: $tc not installed — skipped"
        continue
    fi
    [ "$got" = "$LINKED" ] || fail "$tc bundles LLVM $got but axle_codegen links LLVM $LINKED — the staticlibs' bitcode would be unreadable by the final link, and cross-language LTO would stop silently"
    echo "check_toolchain_llvm_matches: $tc -> LLVM $got (linked: $LINKED) OK"
done
