#!/usr/bin/env bash
# A built archive set carries the toolchain this tree pins — all of it, one
# version.
#
# The compiler passes four staticlibs on every link line. They are separate
# build targets: nothing in `cargo test` produces them, and cargo reports each
# one fresh for the toolchain that built it, so an archive from before a
# toolchain bump stays on disk looking current. What that costs is not a link
# error — it is that the compiler links code which is no longer the code in
# the tree, on every program, and the tests that pass are testing it.
#
# **Measured, so the gate is not sold on the wrong promise.** A set built by
# two rustc versions still links: all four archives bundle their own `std` and
# so all four define `rust_eh_personality`, but the linker collapses those by
# COMDAT without comparing their contents. Rebuilding one archive under the
# previous pin and leaving the other three left every sample in `net/` and
# `concurrency/` building and running exactly as before. Nothing goes red —
# which is the whole reason this has to be a gate and cannot be a test.
#
# **Which toolchain is expected depends on the profile**, because the
# repository deliberately has two. `release-libs` is what
# `tools/scripts/build-libs.sh` writes and what ships: it is built by the dated
# nightly that script names, because `-Zbuild-std` is nightly-only. Every
# other profile is an ordinary `cargo build`, so it carries the
# `rust-toolchain.toml` pin. Comparing either against the other would report a
# mismatch that is the design.
#
# **Both directory shapes, and this is where the gate nearly went blind.** A
# `--target` build nests its output one level deeper, and every line that
# copies a shipped archive reads `target/<triple>/release-libs/`. Walking only
# `target/<profile>/` therefore checks the leftovers of a bare `cargo build
# --profile release-libs` and skips the set that actually ships. Both are
# walked, and the profile is read off the last path segment either way. It
# also reaches `target/<profile>/deps/`, where an un-hashed archive is a
# second trap: the linker searches `deps/` first, so an orphan there shadows
# the fresh copy beside it.
#
# The pin is compared **textually** when it is a version number, which needs
# no toolchain installed and is what the fixtures exercise. A named channel
# (`stable`, `beta`) and the dated nightly are resolved through `rustc +<tc>`,
# and a toolchain that is not installed skips that half loudly rather than
# inventing a verdict.
#
# **The archive is named by the platform, not by the stem.** Cargo writes
# `lib<stem>.a` on Linux and macOS and `<stem>.lib` on Windows MSVC, so a gate
# that looks for `<stem>.a` finds nothing on the two platforms most of this
# work happens on — and answers "no archive built" over a directory holding
# all four. That is the shape the retired raw-builder gate was green in for
# months: a pattern that matches nothing reads exactly like a tree that is
# clean. Every spelling is tried, and the fixtures carry the Unix one.
#
# Skips when a directory holds no archive: a tree that has not built them is
# not a tree with a stale one. `check_staticlib_set_is_complete.sh` is the
# sibling that holds every build *line* to the whole set; this holds what the
# lines produced to one toolchain.

set -uo pipefail

ROOT="${1:-$(pwd)}"
GATE="check_staticlib_toolchain_is_pinned"
SSOT="crates/0-base/axle_common/src/abi/libraries.rs"
PIN_FILE="rust-toolchain.toml"
LIBS_SCRIPT="tools/scripts/build-libs.sh"
# The one directory `tools/scripts/build-libs.sh` writes, and the one whose expected
# toolchain is the nightly rather than the pin.
LIBS_PROFILE="release-libs"

[ -f "$ROOT/$SSOT" ] || { echo "${GATE}: SKIPPED — no ${SSOT} under ${ROOT}"; exit 0; }

mapfile -t STEMS < <(sed -n 's/^pub const [A-Z_]*_STEM: &str = "\([a-z_]*\)";$/\1/p' "$ROOT/$SSOT")
if [ "${#STEMS[@]}" -lt 2 ]; then
    echo "${GATE}: FAIL — read ${#STEMS[@]} archive stem(s) from ${SSOT}; the *_STEM constants moved or were respelled"
    exit 1
fi

PIN="$(sed -n 's/^channel *= *"\([^"]*\)".*/\1/p' "$ROOT/$PIN_FILE" 2>/dev/null | head -1)"
NIGHTLY="$(sed -n 's/^TOOLCHAIN="\${AXLE_LIBS_TOOLCHAIN:-\([^}]*\)}"/\1/p' "$ROOT/$LIBS_SCRIPT" 2>/dev/null | head -1)"

# The `rustc version` an archive built by `$1` would carry, or empty when this
# machine cannot answer. A channel spelled as a version answers itself — the
# check then needs no toolchain installed, which is what lets a fixture pin one.
expected_version() {
    local tc="$1"
    [ -n "$tc" ] || return 0
    case "$tc" in
        [0-9]*.[0-9]*.[0-9]*) printf 'rustc version %s' "$tc"; return 0 ;;
    esac
    rustc "+$tc" -vV 2>/dev/null | sed -n 's/^release: \(.*\)/rustc version \1/p'
}

# The rustc that produced an archive, from the version string its objects
# carry. Empty when the file holds none — a stub, or a toolchain that stops
# embedding it, and either is a reason to say nothing rather than to invent a
# mismatch.
archive_rustc() {
    grep -aoE "rustc version [0-9]+\.[0-9]+\.[0-9]+(-(nightly|beta|alpha))?" "$1" 2>/dev/null \
        | sort -u | tr '\n' ' ' | sed 's/ $//'
}

EXPECT_PIN="$(expected_version "$PIN")"
EXPECT_NIGHTLY="$(expected_version "$NIGHTLY")"

status=0
checked=0

for dir in "$ROOT"/target/*/ "$ROOT"/target/*/*/; do
    [ -d "$dir" ] || continue
    profile="$(basename "$dir")"
    # `deps/` is not a profile of its own — an archive there belongs to the
    # profile above it, and is judged by that one's toolchain.
    if [ "$profile" = "deps" ]; then
        profile="$(basename "$(dirname "$dir")")"
    fi

    if [ "$profile" = "$LIBS_PROFILE" ]; then
        want="$EXPECT_NIGHTLY"; want_name="${NIGHTLY:-<none>} (${LIBS_SCRIPT})"
    else
        want="$EXPECT_PIN";     want_name="${PIN:-<none>} (${PIN_FILE})"
    fi

    found=(); versions=()
    for stem in "${STEMS[@]}"; do
        for name in "lib${stem}.a" "${stem}.lib" "${stem}.a"; do
            if [ -f "${dir}${name}" ]; then
                found+=("${name}")
                versions+=("$(archive_rustc "${dir}${name}")")
                break
            fi
        done
    done
    [ "${#found[@]}" -eq 0 ] && continue

    if [ -z "$want" ]; then
        echo "${GATE}: SKIPPED ${profile} — cannot resolve what ${want_name} produces (toolchain not installed)"
        continue
    fi

    checked=$((checked + 1))
    bad=()
    for i in "${!found[@]}"; do
        [ "${versions[$i]}" = "$want" ] || bad+=("$i")
    done
    [ "${#bad[@]}" -eq 0 ] && continue

    echo "${GATE}: FAIL — ${dir#"$ROOT"/} holds archives from another toolchain"
    echo "  expected ${want} — ${want_name}"
    for i in "${!found[@]}"; do
        mark=" "; for b in "${bad[@]}"; do [ "$b" = "$i" ] && mark="✗"; done
        printf '  %s %-24s %s\n' "$mark" "${found[$i]}" "${versions[$i]:-<no version string>}"
    done
    echo
    echo "  These are linked into every program the compiler builds, and cargo"
    echo "  calls them fresh: they are current for the toolchain that made them."
    echo "  So the tests pass against code the tree no longer contains, and no"
    echo "  link error says so — a mixed set still links."
    echo
    if [ "$profile" = "$LIBS_PROFILE" ]; then
        echo "  Rebuild the shipped set:   ${LIBS_SCRIPT}"
    else
        echo "  Rebuild the set:   cargo build $(printf -- '-p %s ' "${STEMS[@]}")"
    fi
    status=1
done

if [ "$status" -eq 0 ]; then
    if [ "$checked" -eq 0 ]; then
        echo "${GATE}: SKIPPED — no archive built under ${ROOT}/target"
    else
        echo "${GATE}: OK (${checked} archive set(s) carry the toolchain their directory pins)"
    fi
fi
exit "$status"
