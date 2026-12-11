#!/usr/bin/env bash
# R-07 — every library crate declares its layer and its in-workspace edges at
# the top of its own `lib.rs`, and the declaration matches the manifest.
#
# Why the second half is the point. The directory tree encodes the *pipeline
# stage* (`0-base`, `1-frontend`, `2-sema`, …) and the layer model encodes
# *dependency depth*, and the two disagree exactly at the L0 kernels, which are
# filed under the phase that consumes them. So `crates/0-base/axle_hir`
# depending on `crates/2-sema/axle_sema_kernel` reads as an upward edge and is
# not one — a question every reader of that manifest asks once, and answers by
# leaving the file.
#
# A header answers it where it is asked. But a header nothing checks is a
# comment, and a comment about a dependency list rots the first time the list
# changes (CONV-031). So the `Depends on:` line is cross-checked against the
# manifest's `[dependencies]`: adding an `axle_*` dependency fails this gate
# until the header names it. The cross-check is the half that makes the
# declaration a fact rather than a claim — a gate that only checked the two
# lines exist would accept a header saying the wrong thing.
#
# Checked:
#   1. every `crates/*/*/src/lib.rs` carries `//! Layer: L<0-4>`;
#   2. it carries a `//! Depends on:` line;
#   3. that declaration — the whole paragraph that starts at `Depends on:` —
#      names exactly the `axle_*` crates of `[dependencies]`: no missing entry,
#      no entry the manifest does not have.
#
# `[dev-dependencies]` are deliberately out of scope: a test edge is not a
# layering edge (`check_layers.sh` takes the same view), and `axle_sema_facts`
# depends on `axle_sema` for its test harness alone.

set -euo pipefail

ROOT="${1:-$(pwd)}"
CRATES_DIR="${ROOT}/crates"

# Crates with no `src/lib.rs` (pure binaries) have no header to carry and are
# skipped rather than failed — the rule is about a library's public identity.

EXIT=0
CHECKED=0

# The `axle_*` keys of a manifest's `[dependencies]` block, one per line,
# sorted. Only that block: `[dev-dependencies]` and `[build-dependencies]` are
# not layering edges.
manifest_deps() {
    local manifest="$1" line in_block=0 name
    while IFS= read -r line || [[ -n "$line" ]]; do
        case "$line" in
            '[dependencies]'*) in_block=1; continue ;;
            '['*) in_block=0; continue ;;
        esac
        ((in_block)) || continue
        [[ "$line" =~ ^[[:space:]]*(axle_[a-z_]+) ]] || continue
        name="${BASH_REMATCH[1]}"
        echo "$name"
    done <"$manifest" | sort -u
}

# The `axle_*` crates named by the `//! Depends on:` declaration, sorted. The
# declaration is a paragraph, not a line: it starts at `Depends on:` and runs
# through the `//!` lines that continue it, up to the blank `//!` line (or the
# first line that is not a `//!` comment) that ends it. A header that wraps at
# the width `rustfmt` keeps is the ordinary case, and reading only its first
# line declared every wrapped header incomplete. Prose after the paragraph is
# out of scope: a crate it merely mentions is not an edge it declares.
#
# The line may annotate each crate with its layer — `axle_common (L1)` — which
# is for the reader; only the crate names are compared. A line ending is not part
# of a line: a checkout that writes CRLF reads the same paragraph.
declared_deps() {
    local lib="$1" paragraph
    paragraph=$(awk '
        { sub(/\r$/, "") }
        /^\/\/! Depends on:/ { inside = 1 }
        inside && /^\/\/! ?$/ { exit }
        inside && !/^\/\/!/  { exit }
        inside                { print }
    ' "$lib")
    [[ -z "$paragraph" ]] && return 0
    # `|| true`: a crate with no in-workspace edge declares "nothing", and a
    # grep that matches nothing exits 1 — which under `set -e` would abort the
    # gate mid-scan and report a partial tree as green.
    { grep -o 'axle_[a-z_]*' <<<"$paragraph" || true; } | sort -u
}

while IFS= read -r manifest; do
    dir=${manifest%/Cargo.toml}
    crate=${dir##*/}
    lib="${dir}/src/lib.rs"
    if [[ ! -f "$lib" ]]; then
        # A binary-only crate has no library to declare a layer on; a crate
        # whose manifest promises a `[lib]` that is not where the gate reads it
        # would otherwise leave the check unrun and the count unchanged.
        if grep -qE '^\[lib\]' "$manifest"; then
            echo "[R-07] ${crate}: Cargo.toml has a [lib] table but src/lib.rs does not exist — the gate cannot read its declaration"
            EXIT=1
        fi
        continue
    fi
    CHECKED=$((CHECKED + 1))

    if ! grep -qE '^//! Layer: L[0-4]' "$lib"; then
        echo "[R-07] ${crate}: src/lib.rs has no '//! Layer: L<0-4>' declaration"
        EXIT=1
        continue
    fi

    if ! grep -q '^//! Depends on:' "$lib"; then
        echo "[R-07] ${crate}: src/lib.rs has no '//! Depends on:' declaration"
        EXIT=1
        continue
    fi

    actual=$(manifest_deps "$manifest")
    declared=$(declared_deps "$lib")

    missing=$(comm -23 <(echo "$actual") <(echo "$declared") | tr '\n' ' ')
    extra=$(comm -13 <(echo "$actual") <(echo "$declared") | tr '\n' ' ')

    if [[ -n "${missing// /}" ]]; then
        echo "[R-07] ${crate}: manifest depends on [${missing% }] but the header does not name it"
        EXIT=1
    fi
    if [[ -n "${extra// /}" ]]; then
        echo "[R-07] ${crate}: header names [${extra% }] but the manifest does not depend on it"
        EXIT=1
    fi
done < <(find "$CRATES_DIR" -maxdepth 3 -type f -name Cargo.toml 2>/dev/null | sort)

# Tripwire: a path change that resolves no manifest would report OK over an
# unscanned tree, which is the failure this whole suite exists to prevent.
if [[ "$CHECKED" -eq 0 ]]; then
    echo "[R-07] no crate with a src/lib.rs was scanned — the gate looked at nothing"
    exit 1
fi

if [[ "$EXIT" -eq 0 ]]; then
    echo "OK: every library crate declares its layer and its edges (${CHECKED} crates checked)."
fi
exit "$EXIT"
