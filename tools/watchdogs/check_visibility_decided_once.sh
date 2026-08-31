#!/usr/bin/env bash
# Reject a second resolution of the visibility ladder.
#
# One ladder governs every class member, field and method alike, and
# `hir_builder::visibility::is_visible_here` is the single function that turns a
# rung into a verdict. A second `match` over the ladder is not a style problem:
# the two copies answer the same question, and the day one of them learns a new
# rung — or reads `declared_by` where the other reads the receiver — a member is
# reachable through one kind of access and refused through the other, with
# nothing red to say so. That is exactly the drift the shared resolver removed:
# the method half used to answer by *name* (a `__` prefix) while the field half
# answered by rung.
#
# The signature of a full resolution is a `match` that names the three rungs no
# partial reading needs together — `Derived`, `File` and `Crate`. A projection
# between the source ladder and the coarser one the metadata blob records
# mentions at most two of them and is not caught.
#
# Allowlisted, with the reason:
#   * hir_builder/visibility/  — the resolver itself, which is the point.
#   * error/msg/access.rs      — the refusal's wording. It names each rung to
#                                say who *is* admitted ("only the file
#                                declaring `X` reaches it"), which is prose
#                                about the verdict, not a second verdict. It
#                                decides nothing: it runs only once the
#                                resolver has already refused.

set -euo pipefail

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/2-sema/axle_sema/src"

[[ -d "$TARGET" ]] || { echo "OK: no ${TARGET} to scan."; exit 0; }

ALLOWED_RESOLVER="hir_builder/visibility/"
ALLOWED_WORDING="error/msg/access.rs"

offenders=()
while IFS= read -r file; do
    rel="${file#"${ROOT}"/}"
    [[ "$rel" == *"$ALLOWED_RESOLVER"* ]] && continue
    [[ "$rel" == *"$ALLOWED_WORDING" ]] && continue
    # All three arms in one file is a full reading of the ladder. Matched per
    # arm rather than as one expression because rustfmt splits a long `match`
    # arm across lines, and a gate that knows only the joined shape is blind to
    # the formatted one.
    grep -q 'Visibility::Derived *=>' "$file" || continue
    grep -q 'Visibility::File *=>' "$file" || continue
    grep -q 'Visibility::Crate *=>' "$file" || continue
    offenders+=("$rel")
done < <(grep -rl 'Visibility::' "$TARGET" --include='*.rs' 2>/dev/null || true)

if ((${#offenders[@]})); then
    echo "The visibility ladder is resolved somewhere other than its resolver:"
    printf '  [FORBIDDEN] %s\n' "${offenders[@]}"
    echo
    echo "Route the question through hir_builder::visibility::is_visible_here,"
    echo "which answers it once for a field and a method alike. A projection"
    echo "onto the metadata blob's coarser rungs belongs beside the ladder too."
    exit 1
fi

echo "OK: the visibility ladder is resolved in one place under ${TARGET}."
