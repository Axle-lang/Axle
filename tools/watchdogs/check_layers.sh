#!/usr/bin/env bash
# Verify the L0-L4 architectural layering rules (R-01 … R-09, see
# docs/internal/overview/crate-layout.md and CONV §0/§1).
#
# The script only inspects `[dependencies]` blocks — `[dev-dependencies]`
# are allowed to reach across layers (tests in axle_codegen pulling in
# axle_parser+axle_sema is fine).
#
# Behaviour:
#   * New violations (any rule whose hit isn't on `KNOWN_VIOLATIONS`) →
#     exit 1.
#   * Allowlisted violations → printed with a WARN prefix, exit 0.
#   * No violations at all → "OK", exit 0.

set -euo pipefail

ROOT="${1:-$(pwd)}"
CRATES_DIR="${ROOT}/crates"

# Format: "<crate> <forbidden_dep> <reason>"
RULES=(
    "axle_ast                 axle_lexer               L1 cannot depend on L2"
    "axle_ast                 axle_parser              L1 cannot depend on L2"
    "axle_ast                 axle_sema                L1 cannot depend on L2"
    "axle_ast                 axle_codegen             L1 cannot depend on L3"
    "axle_ast                 axle_runtime             L1 cannot depend on L3"
    "axle_ast                 axle_stdlib              L1 cannot depend on L3"
    "axle_hir                 axle_lexer               L1 cannot depend on L2"
    "axle_hir                 axle_parser              L1 cannot depend on L2"
    "axle_hir                 axle_sema                L1 cannot depend on L2"
    "axle_hir                 axle_codegen             L1 cannot depend on L3"
    "axle_hir                 axle_runtime             L1 cannot depend on L3"
    "axle_hir                 axle_stdlib              L1 cannot depend on L3"
    "axle_diagnostics         axle_ast                 L1 must not depend on AST shape"
    "axle_diagnostics         axle_hir                 L1 must not depend on HIR shape"
    "axle_diagnostics         axle_lexer               L1 cannot depend on L2"
    "axle_diagnostics         axle_parser              L1 cannot depend on L2"
    "axle_diagnostics         axle_sema                L1 cannot depend on L2"
    "axle_diagnostics         axle_codegen             L1 cannot depend on L3"
    "axle_codegen_lowering       axle_ast                 CODEGEN must read HIR only"
    "axle_codegen_lowering       axle_lexer               CODEGEN must read HIR only"
    "axle_codegen_lowering       axle_parser              CODEGEN must read HIR only"
    "axle_codegen_lowering       axle_sema                CODEGEN must not import sema"
    "axle_codegen_lowering       axle_sema_core           CODEGEN must not import sema"
    "axle_codegen_lowering       axle_sema_lowering       CODEGEN must not import sema"
    "axle_codegen_lowering       axle_sema_passes         CODEGEN must not import sema"
    "axle_codegen_lowering       axle_codegen             The lowering is driven: it names no driver"
    "axle_codegen_lowering       axle_cli                 L3 cannot depend on L4"
    "axle_codegen_lowering       axle_lsp                 L3 cannot depend on L4"
    "axle_codegen             axle_ast                 CODEGEN must read HIR only"
    "axle_codegen             axle_lexer               CODEGEN must read HIR only"
    "axle_codegen             axle_parser              CODEGEN must read HIR only"
    "axle_codegen             axle_sema                CODEGEN must not import sema"
    "axle_codegen             axle_sema_core           CODEGEN must not import sema"
    "axle_codegen             axle_sema_lowering       CODEGEN must not import sema"
    "axle_codegen             axle_sema_passes         CODEGEN must not import sema"
    "axle_codegen             axle_cli                 L3 cannot depend on L4"
    "axle_codegen             axle_lsp                 L3 cannot depend on L4"
    "axle_project             axle_sema                Project resolution stops at the parser (no sema)"
    "axle_project             axle_sema_core           Project resolution stops at the parser (no sema)"
    "axle_project             axle_sema_lowering       Project resolution stops at the parser (no sema)"
    "axle_project             axle_sema_passes         Project resolution stops at the parser (no sema)"
    "axle_project             axle_codegen             Project resolution must not depend on codegen"
    "axle_project             axle_codegen_lowering       Project resolution must not depend on codegen"
    "axle_project             axle_runtime             Project resolution must not depend on the runtime"
    "axle_project             axle_cli                 L3 cannot depend on L4"
    "axle_project             axle_lsp                 L3 cannot depend on L4"
    "axle_sema_facts           axle_sema                The shared fact layer sits BELOW every pass family"
    "axle_sema_facts           axle_lexer               Derived facts read the HIR, never source"
    "axle_sema_facts           axle_parser              Derived facts read the HIR, never the AST"
    "axle_sema_facts           axle_ast                 Derived facts read the HIR, never the AST"
    "axle_sema_facts           axle_codegen             A fact is derived before codegen, not from it"
    "axle_sema_facts           axle_codegen_lowering       A fact is derived before codegen, not from it"
    "axle_sema_facts           axle_sema_core           The shared fact layer names no diagnostic of sema"
    "axle_sema_facts           axle_sema_lowering       The shared fact layer sits BELOW the lowering"
    "axle_sema_facts           axle_sema_passes         The shared fact layer sits BELOW every pass family"
    "axle_sema_core           axle_ast                 What lowering and the passes share reads no AST"
    "axle_sema_core           axle_sema_lowering       The shared vocabulary sits BELOW the lowering"
    "axle_sema_core           axle_sema_passes         The shared vocabulary sits BELOW the passes"
    "axle_sema_core           axle_sema                The shared vocabulary sits BELOW the driver"
    "axle_sema_lowering       axle_sema_passes         Lowering cannot ask what runs on the HIR it builds"
    "axle_sema_lowering       axle_sema                The lowering sits BELOW the driver"
    "axle_sema_lowering       axle_codegen             The lowering sits before codegen"
    "axle_sema_lowering       axle_codegen_lowering       The lowering sits before codegen"
    "axle_sema_lowering       axle_parser              The lowering is handed an AST, it parses nothing"
    "axle_sema_lowering       axle_lexer               The lowering is handed an AST, it reads no source"
    "axle_sema_passes         axle_sema_lowering       A pass cannot ask how the HIR was produced"
    "axle_sema_passes         axle_ast                 A pass reads the HIR, never the AST"
    "axle_sema_passes         axle_parser              A pass reads the HIR, never the AST"
    "axle_sema_passes         axle_lexer               A pass reads the HIR, never source"
    "axle_sema_passes         axle_sema                The passes sit BELOW the driver"
    "axle_sema_passes         axle_codegen             A pass runs before codegen, not from it"
    "axle_sema_passes         axle_codegen_lowering       A pass runs before codegen, not from it"
    "axle_sema_kernel         axle_sema_facts           kernel must not depend on an Axle fact layer (R-09)"
    "axle_codegen_llvm_kernel axle_sema_facts           kernel must not depend on an Axle fact layer (R-09)"
    "axle_sema_kernel         axle_hir                 kernel must not depend on the HIR (R-09)"
    "axle_sema_kernel         axle_ast                 kernel must not depend on the AST (R-09)"
    "axle_sema_kernel         axle_sema                kernel sits below sema (R-09)"
    "axle_sema_kernel         axle_diagnostics         kernel depends only on axle_common (R-09)"
    "axle_interval            axle_sema_kernel         The interval algebra sits below the engines that solve over it"
    "axle_sema_ownership      axle_hir                 The release engine is generic over names: it reads no HIR node"
    "axle_sema_ownership      axle_ast                 The release engine reads no AST"
    "axle_sema_ownership      axle_sema_facts          The release engine sits below the fact layer"
    "axle_sema_ownership      axle_sema_passes         The release engine sits below every pass family"
    "axle_sema_ownership      axle_sema                The release engine sits below the sema driver"
    "axle_codegen_lowering    axle_sema_ownership      CODEGEN must not import sema"
    "axle_codegen             axle_sema_ownership      CODEGEN must not import sema"
    "axle_hir_core            axle_sema_kernel         The vocabulary of the HIR names no engine of sema"
    "axle_hir_core            axle_diagnostics         The vocabulary carries no span: a span belongs to a node"
    "axle_hir_core            axle_sema_decisions      The vocabulary of the HIR names no record of a compilation run"
    "axle_hir                 axle_sema_decisions      The model of a program names no record of a compilation run"
    "axle_hir                 axle_hir_exports         The model of a program names no export blob of a library"
    "axle_codegen_llvm_kernel axle_hir                 kernel must not depend on the HIR (R-09)"
    "axle_codegen_llvm_kernel axle_ast                 kernel must not depend on the AST (R-09)"
    "axle_codegen_llvm_kernel axle_sema                kernel sits below sema (R-09)"
    "axle_codegen_llvm_kernel axle_codegen             kernel sits below codegen (R-09)"
    "axle_codegen_llvm_kernel axle_codegen_lowering       kernel sits below codegen (R-09)"
    "axle_codegen_kernel        axle_codegen_llvm_kernel The neutral core names no code generator"
    "axle_codegen_kernel        inkwell                  The neutral core names no code generator"
    "axle_codegen_kernel        axle_common              The neutral core names no Axle vocabulary: it has no dependency"
    "axle_codegen_kernel        axle_hir                 kernel must not depend on the HIR (R-09)"
    "axle_codegen_kernel        axle_codegen             kernel sits below codegen (R-09)"
    "axle_codegen_kernel        axle_codegen_lowering       kernel sits below codegen (R-09)"
    "axle_link                axle_codegen_llvm_kernel The link names no back end: it is lent its linker"
    "axle_link                inkwell                  The link names no back end: it is lent its linker"
    "axle_link                axle_codegen             The link is handed objects by codegen, not the reverse"
    "axle_link                axle_codegen_lowering       The link reads object files, never the program"
    "axle_link                axle_hir                 The link reads object files, never the program"
    "axle_link                axle_sema_facts           The link reads object files, never the program"
    "axle_link                axle_sema                The link reads object files, never the program"
    "axle_link                axle_diagnostics         A link failure is about a file or a host, never a span"
    "axle_codegen_llvm_kernel axle_link                kernel sits below the link (R-09)"
    "axle_runtime             axle_sema                Runtime cannot depend on sema"
    "axle_runtime             axle_sema_core           Runtime cannot depend on sema"
    "axle_runtime             axle_sema_lowering       Runtime cannot depend on sema"
    "axle_runtime             axle_sema_passes         Runtime cannot depend on sema"
    "axle_runtime             axle_codegen             Runtime cannot depend on codegen"
    "axle_runtime             axle_codegen_lowering       Runtime cannot depend on codegen"
    "axle_runtime             axle_cli                 L3 cannot depend on L4"
    "axle_runtime             axle_lsp                 L3 cannot depend on L4"
)

# Allowlisted cross-layer dependencies, each "<crate>:<forbidden>".
# Empty: every crate currently honours R-01 … R-08. An entry here
# downgrades one rule hit to a warning and must carry a justification.
KNOWN_VIOLATIONS=()

# Read the `[dependencies]` block of a Cargo.toml into the `DEPS` cache, keyed
# by crate. Pure bash, and cached: the manifests are a few hundred bytes each
# and the rules share crates heavily, so each one is read at most once.
declare -A DEPS=()
declare -A DEPS_LOADED=()

load_deps() {
    local crate="$1" manifest="$2" line in_block=0 acc=""
    [[ -n "${DEPS_LOADED[$crate]+x}" ]] && return 0
    DEPS_LOADED[$crate]=1
    while IFS= read -r line || [[ -n "$line" ]]; do
        case "$line" in
            '[dependencies]'*) in_block=1; continue ;;
            '['*) in_block=0; continue ;;
        esac
        ((in_block)) && acc+="${line}"$'\n'
    done <"$manifest"
    DEPS[$crate]=$acc
}

is_known() {
    local key="$1"
    for k in "${KNOWN_VIOLATIONS[@]}"; do
        if [[ "$k" == "$key" ]]; then return 0; fi
    done
    return 1
}

# `true` when the dependency block declares <forbidden>, either as a bare key
# or through a path pointing at it. Tested line by line: bash's `=~` anchors on
# the whole string, so `^…` against a multi-line block would only ever see the
# first line — a gate that silently checked one dependency per crate.
declares_dep() {
    local block="$1" forbidden="$2" line
    while IFS= read -r line; do
        # `axle_sema = "…"` / `axle_sema = { … }` — the bare key.
        [[ "$line" =~ ^[[:space:]]*${forbidden}[[:space:]]*= ]] && return 0
        # `axle_sema.workspace = true`, and any other dotted sub-key
        # (`.version`, `.features`, `.optional`). **This is the form every
        # dependency in this workspace takes**, and a pattern that required
        # the `=` to follow the name immediately matched none of them: the
        # gate reported "OK … 48 crates checked" over a tree it had not read,
        # and a planted `axle_ast -> axle_sema` — the very pair the table
        # names — passed. A rule that cannot see the spelling in front of it
        # certifies nothing.
        [[ "$line" =~ ^[[:space:]]*${forbidden}[[:space:]]*\. ]] && return 0
        # `{ path = "../../2-sema/axle_sema" }` — a path dependency naming it.
        [[ "$line" =~ path[[:space:]]*=[[:space:]]*\"[^\"]*${forbidden}\" ]] && return 0
    done <<<"$block"
    return 1
}

EXIT=0
WARN_COUNT=0
NEW_COUNT=0
MATCHED_CRATES=0

# One tree walk for every manifest, indexed by crate name. Resolving by search
# rather than by fixed depth is deliberate — crates live under a subsystem dir
# (`crates/<N-layer>/<crate>/Cargo.toml`), so a flat `crates/<crate>/Cargo.toml`
# path silently misses every crate and the gate no-ops to green, the drift the
# `MATCHED_CRATES` tripwire below exists to catch.
declare -A MANIFEST=()
while IFS= read -r toml; do
    dir=${toml%/Cargo.toml}
    MANIFEST[${dir##*/}]=$toml
done < <(find "$CRATES_DIR" -maxdepth 3 -type f -name Cargo.toml 2>/dev/null)

for rule in "${RULES[@]}"; do
    read -r crate forbidden reason <<<"$rule"

    cargo_toml=${MANIFEST[$crate]-}
    if [[ -z "$cargo_toml" || ! -f "$cargo_toml" ]]; then continue; fi
    MATCHED_CRATES=$((MATCHED_CRATES + 1))

    load_deps "$crate" "$cargo_toml"
    block=${DEPS[$crate]}
    if [[ -z "$block" ]]; then continue; fi

    if declares_dep "$block" "$forbidden"; then
        key="${crate}:${forbidden}"
        if is_known "$key"; then
            echo "[WARN — allowlisted violation] ${crate} -> ${forbidden}"
            echo "                                ${reason}"
            WARN_COUNT=$((WARN_COUNT + 1))
        else
            echo "[LAYER VIOLATION] ${crate} -> ${forbidden}"
            echo "                  ${reason}"
            NEW_COUNT=$((NEW_COUNT + 1))
            EXIT=1
        fi
    fi
done

# ── Derived pass: every crate, not only the ones somebody enumerated ────────
#
# The table above names the pairs somebody enumerated. A crate nobody thought
# to add is checked by none of them, and reports "OK" — which is how the three
# crates this repository gained most recently came to have no layer rule at
# all. The rule is not a list, it is a comparison: a dependency's declared
# layer must not be *above* its dependent's.
#
# Same-layer edges are not violations. `axle_parser -> axle_lexer`,
# `axle_hir -> axle_common` and eleven more are how the tiers are actually
# built; "dependencies point down" forbids climbing, not sharing a rung.
#
# The layer comes from the `//! Layer: LN` line `check_layer_declaration.sh`
# already holds to the manifest, so the two gates read the same source: that
# one says the declaration is honest, this one says the edge descends.
declare -A LAYER_OF=()
for crate in "${!MANIFEST[@]}"; do
    lib="${MANIFEST[$crate]%/Cargo.toml}/src/lib.rs"
    [[ -f "$lib" ]] || continue
    n=$(grep -m1 -oE '^//! Layer: L[0-9]' "$lib" 2>/dev/null | grep -oE '[0-9]$' || true)
    [[ -n "$n" ]] && LAYER_OF[$crate]=$n
done

# Upward edges that are declared and accepted, each "<crate>:<dep>". An entry
# here is a claim somebody made, not a hole. None stands today: the vocabulary
# every kernel reads (`axle_common`) sits on L0 with them.
DECLARED_UPWARD=()

is_declared_upward() {
    local key="$1" k
    for k in "${DECLARED_UPWARD[@]}"; do [[ "$k" == "$key" ]] && return 0; done
    return 1
}

DERIVED_CHECKED=0
for crate in "${!LAYER_OF[@]}"; do
    load_deps "$crate" "${MANIFEST[$crate]}"
    block=${DEPS[$crate]}
    [[ -z "$block" ]] && continue
    DERIVED_CHECKED=$((DERIVED_CHECKED + 1))
    for dep in "${!LAYER_OF[@]}"; do
        [[ "$dep" == "$crate" ]] && continue
        declares_dep "$block" "$dep" || continue
        (( LAYER_OF[$dep] > LAYER_OF[$crate] )) || continue
        key="${crate}:${dep}"
        if is_declared_upward "$key"; then
            echo "[WARN — declared upward edge] ${crate} (L${LAYER_OF[$crate]}) -> ${dep} (L${LAYER_OF[$dep]})"
            WARN_COUNT=$((WARN_COUNT + 1))
        else
            echo "[LAYER VIOLATION] ${crate} (L${LAYER_OF[$crate]}) -> ${dep} (L${LAYER_OF[$dep]})"
            echo "                  a dependency must not name a higher layer"
            NEW_COUNT=$((NEW_COUNT + 1))
            EXIT=1
        fi
    done
done

# The derived pass reads layers off `lib.rs`; if none resolved it checked
# nothing, exactly the drift `MATCHED_CRATES` guards for the table above.
#
# Two ways to read nothing, and only one is drift. A tree with no `lib.rs` at
# all is a manifest-only fixture exercising the enumerated table — there is no
# layer to read and nothing is wrong. A tree that *has* library sources and
# still yields no layer is the `//! Layer: LN` line having moved or gone, and
# that must be loud: it is the input this whole pass is computed from.
LIB_COUNT=0
for crate in "${!MANIFEST[@]}"; do
    [[ -f "${MANIFEST[$crate]%/Cargo.toml}/src/lib.rs" ]] && LIB_COUNT=$((LIB_COUNT + 1))
done
if (( DERIVED_CHECKED == 0 && LIB_COUNT > 0 )); then
    echo "FAIL: ${LIB_COUNT} crate(s) have a src/lib.rs and none declares '//! Layer: LN' — the derived layer pass read nothing."
    exit 1
fi

# Tripwire: if not a single rule's crate manifest resolved, the gate scanned
# nothing and its green is meaningless (a path drift like the crate reorg).
# Fail loudly rather than certify layering over zero crates.
if (( MATCHED_CRATES == 0 )); then
    echo "FAIL: layering gate matched no crates — crate-path drift (expected manifests under crates/<layer>/<crate>/)."
    exit 1
fi

if (( EXIT == 0 )); then
    if (( WARN_COUNT == 0 )); then
        echo "OK: layer rules respected across crates/ (${MATCHED_CRATES} crates checked)."
    else
        echo "OK (with ${WARN_COUNT} allowlisted violation(s), ${MATCHED_CRATES} crates checked)."
    fi
fi

exit "$EXIT"
