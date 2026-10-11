#!/usr/bin/env bash
# The `int_to_ptr` sites — where codegen rebuilds a pointer from an integer.
#
# The rule is a property of **code** (which call expressions exist), so it is
# asked of the syntax tree by `axle_internal_lint`'s `int-to-ptr-sites` pass and
# not by a text scan: `int_to_ptr` in a comment, in a doc example, or in the
# advice a diagnostic prints is not a call, and a receiver rustfmt broke onto
# its own line is still the call. This wrapper only runs that pass over the
# given root, so the fixture harness (`test_watchdogs.sh`) can exercise it the
# same way as every text gate.
#
# $1 is the repository root, as for every gate here; the pass reads
# `crates/<layer>/<crate>` under it. The binary is the workspace member, built on
# demand — the DoD runs this after `cargo test --workspace`, so it is warm.

set -uo pipefail

ROOT="${1:-$(pwd)}"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

exec cargo run --quiet --manifest-path "${HERE}/../../Cargo.toml" \
    -p axle_internal_lint -- "$ROOT" --rule int-to-ptr-sites
