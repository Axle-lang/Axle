#!/usr/bin/env bash
# A stdlib handle class's two releases stay two.
#
# A handle class's instance *is* the address of a Rust `Box`, so handing the
# registry slot back reconstructs that box — the one operation in the whole
# surface that must happen exactly once. `Closeable` promises the opposite
# about `close()`: that a program may call it as often as it likes. Spelling
# both as `close()` made the safe call the double-free.
#
# Two rules, one per direction the collapse can come back:
#
#   1. A `Closeable` handle class declares `__release`. Without it
#      `synthesize` finds no teardown, stamps no `CloseStdlibHandle`, and the
#      box is never freed — a leak, silent, with the program still correct.
#   2. No `_close` shim calls `handles::release`. That is the crash: the
#      compiler stamps its own release on top of the one the source already
#      made.
#
# The rules are on the *declaration* and on the *shim*, not on a comment,
# because those are what the two failures are made of.

set -uo pipefail

ROOT="${1:-$(pwd)}"
STDLIB="$ROOT/crates/5-stdlib/axle_stdlib"
AXLE_DIRS=("$STDLIB/axle" "$ROOT/crates/4-runtime/axle_runtime/axle")

EXIT=0

# `Closeable` reaches a class through a trait as well as directly: `trait
# Channel : Closeable` makes every `Channel` implementor closeable, and a rule
# that read only the class's own inheritance line would not see it. The
# alternation is built from every trait that extends `Closeable`, so a new
# such trait is covered without touching this file.
#
# Spelled as an ERE, not with `\<` / `\>`: those are gawk-only, and under mawk
# they match nothing — which left rule 1 accepting its own reject fixture.
CLOSEABLE_NAMES="Closeable"
while IFS= read -r trait; do
    CLOSEABLE_NAMES="${CLOSEABLE_NAMES}|${trait}"
done < <(find "${AXLE_DIRS[@]}" -name "*.axle" 2>/dev/null \
    | xargs -r grep -hE '^(pub )?trait [A-Za-z_][A-Za-z0-9_]*[[:space:]]*:[^{]*Closeable' \
    | sed -E 's/^(pub )?trait ([A-Za-z_][A-Za-z0-9_]*).*/\2/' | sort -u)
CLOSEABLE_RE=":[^{]*(^|[^A-Za-z0-9_])(${CLOSEABLE_NAMES})([^A-Za-z0-9_]|$)"

# ── 1. every Closeable handle class declares `__release` ────────────────
while IFS= read -r file; do
    hits=$(awk -v closeable_re="$CLOSEABLE_RE" '
        /^class [A-Za-z_]/ {
            cls = $2
            sub(/[^A-Za-z0-9_].*/, "", cls)
            in_class    = 1
            closeable   = ($0 ~ closeable_re)
            is_handle   = 0
            has_release = 0
        }
        in_class && /extern "C" fn [A-Za-z_][A-Za-z0-9_]*[[:space:]]*\(self/ { is_handle = 1 }
        in_class && /extern "C" fn __release[[:space:]]*\(self/             { has_release = 1 }
        {
            depth += gsub(/{/, "{") - gsub(/}/, "}")
            if (in_class && depth == 0) {
                if (closeable && is_handle && !has_release) { print cls }
                in_class = 0
            }
        }
    ' "$file")
    [[ -z "$hits" ]] && continue
    rel="${file#"$ROOT/"}"
    while IFS= read -r cls; do
        echo "[HANDLE RELEASE] $rel: class $cls is a Closeable handle class with no 'extern \"C\" fn __release(self)'"
        EXIT=1
    done <<< "$hits"
done < <(find "${AXLE_DIRS[@]}" -name "*.axle" 2>/dev/null)

# ── 2. no `_close` shim hands the registry slot back ────────────────────
while IFS= read -r file; do
    hits=$(awk '
        /^fn __axle_stdlib_[A-Za-z0-9_]*_close\(/ { in_close = 1; depth = 0; opened = 0 }
        in_close && /handles::release::</ { print FILENAME ":" FNR }
        in_close {
            depth += gsub(/{/, "{") - gsub(/}/, "}")
            if (depth > 0) { opened = 1 }
            if (opened && depth == 0) { in_close = 0 }
        }
    ' "$file")
    [[ -z "$hits" ]] && continue
    while IFS= read -r hit; do
        echo "[HANDLE RELEASE] ${hit#"$ROOT/"}: a close() shim calls handles::release — the registration is released by __release, once, by the compiler"
        EXIT=1
    done <<< "$hits"
done < <(find "$STDLIB/native" -name "*.rs" 2>/dev/null)

if [[ $EXIT -eq 0 ]]; then
    echo "OK: every Closeable handle class releases its registration through __release."
fi
exit "$EXIT"
