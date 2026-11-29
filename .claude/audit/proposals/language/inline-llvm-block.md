# Plan — Inline LLVM IR block (`llvm<T>(…) { … }`)

> **VIABLE — unexecuted.** Nothing of this construct is in the tree: no
> `llvm` token in `axle_lexer/src/token.rs` or `keywords.rs`, no
> `ExpressionKind::LlvmInlineIr`, no `HirExprKind::InlineLlvm`, no codegen
> lowerer. Every premise below is checked against the current tree.

> Last review: 2026-11-29

## Context

Axle stdlib functions sometimes route through libm/FFI where an LLVM
intrinsic would be faster, and there is no escape hatch for a dev who
wants hand-tuned IR. This adds a **typed inline LLVM IR block** — an
expression carrying a verbatim LLVM IR body with a typed input/output
boundary.

The design preserves the founding contract (**sema decides, codegen
transcribes**) by splitting the construct in two:

- **Interface = sema's job** (no inkwell in sema): typed inputs, a
  declared result type, an unsafe-context gate. Sema type-checks the
  boundary and stamps `result_ty`; it never looks at the body.
- **Body = codegen's job** (inkwell stays in codegen, R-06): an opaque
  `String` wrapped in a synthetic `alwaysinline nounwind` function,
  parsed + verified + linked, then `call`ed. `module.verify()` is the
  safety net that turns malformed IR into a typed `CodegenError`, never
  a crash.

This is the `HirCallTarget::VectorBuiltin` model pushed one notch
further: a new opaque `HirExprKind::InlineLlvm` variant.

## Surface syntax (decided)

```axle
let r: f64 = unsafe {
    llvm<f64>(x: f64, y: f64) {
        %s = fadd double %x, %y
        ret double %s
    }
};
```

- **Unsafe gate** — no grammar change to `unsafe`. The block must sit
  inside an existing `unsafe { }` statement; sema rejects it outside one
  with a new `E0xxx`, reusing the exact `ctx.in_unsafe()` mechanism that
  powers E0707 (raw-pointer ops).
- **Inputs = capture-by-name** — `(x: f64, y: f64)` binds the in-scope
  locals `x`,`y`, type-checks each against its declared type, and exposes
  them to the IR as SSA params `%x`,`%y`. (To feed an arbitrary
  expression, `let` it first — fine for v1.)
- **Output** — one blittable result type in `<…>`: ints (`i8..i64`),
  floats (`f32`/`f64`), `bool`, raw `ptr`. The body must end with
  `ret <ty> %v`. No heap-owned / refcounted types cross the boundary, so
  ownership/escape are untouched.
- **v1 body charset limit (documented)** — the body is captured verbatim
  but is still lexed; the whole-file lexer errors on `$`, `#`, `\` and
  unbalanced `}`. So a v1 body cannot contain attribute groups (`#0`),
  comdats (`$…`), or `\xx` byte-string constants. Put attributes on the
  generated wrapper instead, not in the body. Covers all
  arithmetic/intrinsic snippets (the motivating cases).

## Implementation

### L2 — Lexer (`crates/1-frontend/axle_lexer`)
- `token.rs`: add `#[token("llvm")] Llvm`. Mirror it with `kw::LLVM` in
  the `kw` module — `kw_consts_lex_to_their_token` at the bottom of
  `token.rs` enforces the mirror, so add the assertion there too.
- `token_display.rs`: add the `Token::Llvm => "llvm"` arm and its entry in
  the display table (both are exhaustive).
- `keywords.rs`: add `"llvm"` to the `KEYWORDS` SSOT list — its tests
  assert every reserved word appears there, or tooling (LSP, rename)
  treats it as an identifier.
- `axle_lsp/src/hover_keyword.rs` carries one entry per keyword; add it.

### L2 — Parser (`crates/1-frontend/axle_parser`)
- **Source access**: `Parser` (`parser/mod.rs`) is **not**
  lifetime-parameterised — `pub struct Parser { tokens: Vec<SpannedToken>,
  … }`, built by `Parser::new(tokens)`. Threading a `source: &'a str`
  would put a lifetime on `Parser` and on every `impl Parser` block across
  the crate; carry an owned `String` / `Arc<str>` instead and update the
  constructor's call sites (CLI + LSP + tests) to pass the source they
  already hold.
- **Slice by span, not by a re-derived offset.** `expect_generic_close`
  rewrites tokens **in place** (`>>` → `>`), logged in `token_splits` and
  undone by `with_speculation` on a rolled-back turbofish speculation. So
  the body's byte range must come from the brace tokens' own `SpannedToken`
  spans, which survive that rewrite, never from a running count.
- **AST node** (`crates/0-base/axle_ast/src/expression/mod.rs`): add
  ```rust
  LlvmInlineIr { result_type: AxleType, inputs: Vec<Parameter>, ir_body: String }
  ```
  (reuse the existing `Parameter` struct from
  `axle_ast/src/declaration/function.rs`).
- **Parse entry** (`expressions/prefix.rs`): on `Token::Llvm`,
  1. `maybe_parse_type_args()` (`types.rs`) for `<RetTy>` (exactly one),
  2. a typed param list via the existing `parse_parameter_list()`
     (`declarations/functions.rs`),
  3. expect `{`; take its span end; **brace-count over the token
     stream** (`LBrace`/`RBrace` depth) to the matching `}`; slice the
     source between the two spans for the verbatim body; leave the cursor
     just past the matching `RBrace`. Wrap the descent in `with_depth`
     like every other recursive entry, so a pathological nesting returns a
     `ParseError` rather than overflowing the stack.
  4. build `ExpressionKind::LlvmInlineIr { … }`.

### L1 — HIR (`crates/0-base/axle_hir`)
- `expr/mod.rs`: add
  ```rust
  InlineLlvm { result_ty: HirType, inputs: Vec<HirExpr>, body: String }
  ```
  **`HirExprKind` derives `serde::{Serialize, Deserialize}`**, and
  `HirFunction` — body included — travels in `stdlib_meta.bin`. A new
  variant is a positional-bincode schema change: bump
  `CURRENT_SCHEMA_VERSION`, or `decode_checked` reads an old blob against
  the wrong discriminants. (`stdlib_metadata()` panics on a bad blob, so
  this fails loudly, but at every consumer.)
- `visitor/visit.rs` + `visitor/visit_mut.rs`: add an arm visiting
  `inputs` (body/`result_ty` are leaf data). Exhaustiveness forces this.

### L2 — Sema (`crates/2-sema/axle_sema`)
- New lowerer under `hir_builder/expr/` (e.g. `inline_llvm.rs`):
  - if `!ctx.in_unsafe()` → `ctx.err(SemanticError::inline_llvm_requires_unsafe(span))`;
  - for each input: resolve the named local, `convert_expression`, check
    its type equals the declared type (else a typed mismatch error);
    reject non-blittable declared types (new error);
  - reject a non-blittable `result_type`;
  - `ctx.make_expr(span, result_ty, HirExprKind::InlineLlvm { … })`.
- Wire it into the expression dispatch (`hir_builder/expr/dispatch`).
- New `SemanticError::*` factories (a fresh `E0xxx` for the unsafe gate;
  reuse/extend for type-mismatch + non-blittable). Allocate the code in
  the catalogue (`crates/2-sema/axle_sema/src/error/code.rs`), beside the
  other `unsafe`-confinement codes E0707 (raw-pointer ops) and E0708
  (unchecked index) — the E07xx block runs past E0757, so take the next
  free slot rather than an E07xx gap.
- Add arms wherever an `HirExprKind` match is exhaustive
  (ownership/escape/termination passes) — the compiler will list them.

### L3 — Codegen (`crates/3-codegen/axle_codegen`)
- `hir_codegen/expr/dispatcher.rs`: new exhaustive arm (CONV-003)
  routing to the lowerer.
- New folder `hir_codegen/inline_llvm/mod.rs` — lowerer
  `fn lower(cg, inputs, body, result_ty, expr_id) -> Result<BasicValueEnum, CodegenError>`:
  1. map each `input.ty` and `result_ty` via `HirTypeMapper::map`
     (`hir_codegen/types/table.rs`), reading stamped fields only. The lowerer
     must not reach `cg.hir` — `axle_internal_lint` `hir-read-outside-reading-surface` confines
     that to `hir_codegen/read/`;
  2. build the wrapper module text:
     `define <ret> @<name>(<typed params>) #0 { <body> }` +
     `attributes #0 = { alwaysinline nounwind }`. `<name>` is a
     **generated FFI-visible symbol**, so its factory belongs in
     `axle_common::abi::symbol` beside `spawn_thunk_name` /
     `join_resume_name` (CONV-005), not in `labels/` (CONV-006, which
     carries LLVM labels and globals). Key it on a per-module counter —
     `cg.mcg.thunk_counter` is the precedent
     (`hir_codegen/concurrency/thunk.rs`);
  3. parse the wrapper text. The parse-and-link dance lives in the kernel
     (`axle_codegen_kernel::link`, `import_ir_as_available_externally` /
     `link_bitcode_module`), which already handles the NUL-termination
     assertion, the triple / data-layout copy, and returns a typed
     `ModuleLinkError`. Add a sibling there rather than open-coding
     `MemoryBuffer` + `create_module_from_ir` in the lowerer; map its
     error through a new `error::msg::*` factory (CONV-008);
  4. **verify the parsed sub-module before linking** → a precise per-block
     diagnostic instead of a malformed module reaching the backend;
  5. link it into `cg.mcg.module` through that kernel entry;
  6. lower the input exprs to values and emit the `call` **through
     `cg.ir()`** (the kernel `FnBuilder`, `hir_codegen/ctx/llvm_helpers.rs`).
     A raw `cg.mcg.builder` use is rejected by
     `raw-builder-in-codegen`, and a panicking `into_*_value()` downcast
     by the `axle_internal_lint` rule `panicking-downcast` — use the kernel's fallible
     `expect_*` family, whose `IrError::Shape` `?`-propagates.
- Linking a by-name wrapper does **not** touch the frozen
  `mcg.functions` table (FunctionId-indexed), so CONV-027 holds — note
  this in the module `//!`.
- Keep each new file under the 450 production lines
  `axle_internal_lint` `file-too-long` enforces (CONV-017), with a module `//!` stating
  its pipeline role and entry/exit invariants (CONV-030).

### Tests (`tests/samples/`, `crates/2-sema/axle_sema/tests`)
- `compile_pass`: a real `fadd`/intrinsic block returning the right
  value (also add to the run corpus so the result is checked end-to-end).
- `compile_fail`: block outside `unsafe` (the new E0xxx); input
  type-mismatch; non-blittable result; malformed IR body (verify-caught).
- Sema invariant if the unsafe-gate ordering needs locking.

## Verification

```bash
cargo build -p axle_stdlib -p axle_runtime         # both staticlibs first
cargo build -p axle_cli                            # re-embed the stdlib bitcode
cargo test --workspace
cargo test -p axle_cli --test integration          # compile-and-run corpus
for s in tools/watchdogs/check_*.sh; do bash "$s"; done
bash tools/watchdogs/test_watchdogs.sh             # the gates' own fixtures
cargo clippy --workspace -- -D warnings && cargo fmt --check
# manual end-to-end:
cargo run -p axle_cli -- build sample.axle --emit=llvm   # inspect wrapper + call
cargo run -p axle_cli -- build sample.axle -o out && ./out
```

Expected: the `--emit=llvm` shows the `alwaysinline` wrapper + a `call`;
after opt the snippet is inlined (better than an opaque libm call); a
malformed body fails with a typed `CodegenError`, never a panic; the
block outside `unsafe` fails with the new `E0xxx`.
