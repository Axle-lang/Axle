# Plan — Inline LLVM IR block (`llvm<T>(…) { … }`)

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

### L2 — Lexer (`crates/axle_lexer`)
- `token.rs`: add `#[token("llvm")] Llvm`. Mirror it with `kw::LLVM` in
  the `kw` module (the test at the bottom of `token.rs` enforces the
  mirror).
- `keywords.rs`: add `"llvm"` to the `KEYWORDS` SSOT list.

### L2 — Parser (`crates/axle_parser`)
- **Source access**: thread the source text into `Parser` (new
  `source: &'a str` field on the struct in `parser/mod.rs`, set at
  construction). Needed to slice the IR body verbatim. Update the
  parser's constructor call sites (CLI + LSP + tests) to pass the source
  they already hold.
- **AST node** (`crates/axle_ast/src/expression/mod.rs`): add
  ```rust
  LlvmInlineIr { result_type: AxleType, inputs: Vec<Parameter>, ir_body: String }
  ```
  (reuse the existing `Parameter` struct from `declaration.rs`).
- **Parse entry** (`expressions/prefix.rs`): on `Token::Llvm`,
  1. `maybe_parse_type_args()` (`types.rs`) for `<RetTy>` (exactly one),
  2. a typed param list via the existing `parse_parameter_list()` shape
     (`declarations/functions.rs`),
  3. expect `{`; record its end byte; **brace-count over the token
     stream** (`LBrace`/`RBrace` depth) to the matching `}`; **slice the
     source** `self.source[open_end .. close_start]` for the verbatim
     body; leave the cursor just past the matching `RBrace`.
  4. build `ExpressionKind::LlvmInlineIr { … }`.

### L1 — HIR (`crates/axle_hir`)
- `expr/mod.rs`: add
  ```rust
  InlineLlvm { result_ty: HirType, inputs: Vec<HirExpr>, body: String }
  ```
  `#[derive(Debug, Clone)]` like its siblings (HIR has no serde; stdlib
  metadata serialises signatures, not bodies — confirm no `HirExpr`
  serialization path is hit).
- `visitor/visit.rs` + `visitor/visit_mut.rs`: add an arm visiting
  `inputs` (body/`result_ty` are leaf data). Exhaustiveness forces this.

### L2 — Sema (`crates/axle_sema`)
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
  the E0xxx catalogue.
- Add arms wherever an `HirExprKind` match is exhaustive
  (ownership/escape/termination passes) — the compiler will list them.

### L3 — Codegen (`crates/axle_codegen`)
- `hir_codegen/expr/dispatcher.rs`: new exhaustive arm (CONV-003)
  routing to the lowerer.
- New folder `hir_codegen/inline_llvm/mod.rs` — lowerer
  `fn lower(cg, inputs, body, result_ty, expr_id) -> Result<BasicValueEnum, CodegenError>`:
  1. map each `input.ty` and `result_ty` via `HirTypeMapper::map`
     (read stamped fields only — CONV-001);
  2. build the wrapper module text:
     `define <ret> @<name>(<typed params>) #0 { <body> }` +
     `attributes #0 = { alwaysinline nounwind }`, with `<name>` from a
     **new `labels.rs` factory** `ll_inline_llvm_blk(n)` (CONV-006) keyed
     on a per-module counter (model: the spawn-thunk counter);
  3. parse via `MemoryBuffer::create_from_memory_range` +
     `cg.context.create_module_from_ir` (already used in
     `binary/object.rs`); on parse error → new
     `error::msg::*` factory (CONV-008);
  4. **`sub_module.verify()`** before linking → precise per-block
     diagnostic;
  5. `cg.mcg.module.link_in_module(sub)` (already used in
     `compiler/pipeline.rs`);
  6. lower the input exprs to values, `build_call` the linked function
     by name (`module.get_function`), return its `BasicValueEnum`.
- Linking a by-name wrapper does **not** touch the frozen
  `mcg.functions` table (FunctionId-indexed), so CONV-027 holds — note
  this in the module `//!`.

### Tests (`tests/samples/`, `crates/axle_sema/tests`)
- `compile_pass`: a real `fadd`/intrinsic block returning the right
  value (also add to the run corpus so the result is checked end-to-end).
- `compile_fail`: block outside `unsafe` (the new E0xxx); input
  type-mismatch; non-blittable result; malformed IR body (verify-caught).
- Sema invariant if the unsafe-gate ordering needs locking.

## Verification

```bash
cargo build -p axle_runtime                       # staticlib first
cargo build -p axle_cli                            # re-embed stdlib
cargo test --workspace
cargo test -p axle_cli --test integration          # compile-and-run corpus
for s in tools/check_*.sh; do bash "$s"; done      # all watchdogs
cargo clippy --workspace -- -D warnings && cargo fmt --check
# manual end-to-end:
cargo run -p axle_cli -- build sample.axle --emit=llvm   # inspect wrapper + call
cargo run -p axle_cli -- build sample.axle -o out && ./out
```

Expected: the `--emit=llvm` shows the `alwaysinline` wrapper + a `call`;
after opt the snippet is inlined (better than an opaque libm call); a
malformed body fails with a typed `CodegenError`, never a panic; the
block outside `unsafe` fails with the new `E0xxx`.
