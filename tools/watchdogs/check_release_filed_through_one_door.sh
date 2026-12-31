#!/usr/bin/env bash
# A release is filed through one door, and an origin is stated at one.
#
# `ReleaseLedger` grants a release only against a backing whose `Origin`
# somebody stated, and `drop_insertion::ledger::release::file_release` is the door that
# states it: it joins the backing the initialiser reaches, originates when that
# backing has none, claims, and registers the cleanup the claim earns. A
# producer that calls `claim` or `originate` on its own does none of that — it
# can grant a release on storage this body never obtained, which is the exact
# defect the origin was introduced to refuse (a getter's buffer freed by its
# caller).
#
# So:
#   * `originate(` — `drop_insertion/ledger/release.rs`, plus `own_params.rs`.
#   * `claim(` — the same door, plus `field_store.rs` and `store_rebind.rs`.
#
# Three allowed sites, each with its reason, and a fourth must justify itself
# the same way:
#
#   * `own_params.rs` states the origin of an `own` parameter's backing. The
#     transfer *is* the acquisition, and it is known before the walk begins —
#     earlier than any door could be called. It deliberately files no claim:
#     the entry binding below it is a declaration, and that declaration goes
#     through the door, `alias`ing onto this very backing.
#   * `field_store.rs`'s `offer_to_readers` hands the value a field store
#     displaces to a local that still reads it. It cannot use the
#     door, because the door registers the cleanup in the *innermost* block and
#     this release is owed at the reader's own — a different question, not a
#     different answer.
#   * `store_rebind.rs`'s `pass_release_to` hands the release of one
#     backing from the name that was its last word to the name that joined it
#     (`buf = bigger;`). The origin was stated when the source was declared,
#     so there is nothing to derive, and the cleanup is owed in the target's
#     own declaring block — where a declaration's entry, when the target has
#     one, already releases whatever the name holds at exit, so none is added
#     a second time.
#
# The other ledger operations are deliberately not gated. `alias`, `repoint`,
# `withhold`, `withdraw` and `rebind` state what happened to a *name*, and the
# sites that know that are spread by construction — a declaration, a
# reassignment, an explicit free. Gating them would be a list of everywhere,
# which is not an invariant.
#
# Tolerated: `#[cfg(test)]` modules and `tests/` directories.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/watchdogs/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
# Scoped to `drop_insertion`, which owns the ledger this door guards.
TARGET_DIR="${ROOT}/crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion"

DOOR="drop_insertion/ledger/release.rs"  # the one door
ORIGIN_ALSO="drop_insertion/bindings/own_params.rs"
CLAIM_ALSO="drop_insertion/fields/field_store.rs"
CLAIM_ALSO_PASSED="drop_insertion/reclaim/store_rebind.rs"
AUDIT="drop_insertion/ledger/release_audit.rs"  # the one place an ownership trace is printed
# A scope entry registered with no claim. The release door, the definitions, the two doors that
# file one without a claim of their own, the two field-store readers above, the
# declaration of a task handle, which is a scalar and not storage, and the strong
# `Shared<T>` names, whose count is settled name by name (`walk/strong_count.rs`),
# are the whole list.
REGISTER_ALSO=(
    "${DOOR}"
    "drop_insertion/walk/stmt.rs"
    "drop_insertion/ledger/release/inherited.rs"
    "drop_insertion/handles/stores.rs"
    "drop_insertion/walk/decl.rs"
    "drop_insertion/walk/strong_count.rs"
    "${CLAIM_ALSO}"
    "${CLAIM_ALSO_PASSED}"
)

if [[ ! -d "$TARGET_DIR" ]]; then
    echo "OK: nothing to scan."
    exit 0
fi

fail=0

origins=$(scan_production_hits 'releases[[:space:]]*$|\.originate\(' "${TARGET_DIR}" || true)
origins=$(printf '%s\n' "$origins" | grep '\.originate(' || true)
offenders=$(printf '%s\n' "$origins" | grep -v "${DOOR}" | grep -v "${ORIGIN_ALSO}" || true)
if [[ -n "${offenders//[[:space:]]/}" ]]; then
    echo "An origin is stated outside the release door:"
    printf '%s\n' "$offenders" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    fail=1
fi

claims=$(scan_production_hits '\.claim\(' "${TARGET_DIR}" || true)
offenders=$(printf '%s\n' "$claims" | grep -v "${DOOR}" | grep -v "${CLAIM_ALSO}" | grep -v "${CLAIM_ALSO_PASSED}" || true)
if [[ -n "${offenders//[[:space:]]/}" ]]; then
    echo "A release is claimed outside the release door:"
    printf '%s\n' "$offenders" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    fail=1
fi

registrations=$(scan_production_hits 'register_cleanup(_in)?\(' "${TARGET_DIR}" || true)
offenders="$registrations"
for allowed in "${REGISTER_ALSO[@]}"; do
    offenders=$(printf '%s\n' "$offenders" | grep -v "${allowed}" || true)
done
if [[ -n "${offenders//[[:space:]]/}" ]]; then
    echo "A scope entry is registered without a claim, outside the doors:"
    printf '%s\n' "$offenders" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    fail=1
fi

# Matched on the literal, not the macro: rustfmt moves a long format string
# onto the line after `eprintln!(`.
traces=$(scan_production_hits '"\[own\]' "${TARGET_DIR}" || true)
offenders=$(printf '%s\n' "$traces" | grep -v "${AUDIT}" || true)
if [[ -n "${offenders//[[:space:]]/}" ]]; then
    echo "An ownership trace is printed outside release_audit:"
    printf '%s\n' "$offenders" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo "File the verdict in a decision table and let release_audit report it."
    fail=1
fi

if [[ $fail -eq 1 ]]; then
    echo
    echo "File the release through drop_insertion::ledger::release::file_release, which"
    echo "states the origin, claims, and registers the cleanup the claim earns."
    echo "A site that genuinely cannot (a release owed at another block's exit)"
    echo "belongs in this script's allowlist, with its reason."
    exit 1
fi

echo "OK: releases are claimed, and origins stated, through the one door."
