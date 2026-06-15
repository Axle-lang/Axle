# Plan — `abstract` classes & abstract methods (honest, no-virtual-dispatch)

## Context / founding reality
Axle has **no virtual dispatch** — method calls are statically resolved (`resolve_method`
walks `base_chain`, first match wins → a concrete `FunctionId` → direct LLVM call). The
registry-of-concrete-typed-instances pattern works *because* `registry.dirt.surface()` is
typed `Dirt` and resolves to `Dirt::surface` (the override). A call through a *base-typed*
binding (`b : Biome`) resolves to `Biome::surface`, never the override.

`abstract` is therefore a **compile-time contract**, enforced entirely in sema. Codegen
needs (almost) no change: an abstract method lowers to an empty-bodied, never-called
function. "Sema decides, codegen transcribes" (CONV-001).

## Current state (already wired, NOT enforced)
- Lexer: `Token::Abstract` exists (`token.rs:70`), in `KEYWORDS`.
- Parser: `abstract class` → `ClassDecl.is_abstract: bool` (`structs/class.rs:11`).
- AST: `ClassDecl.is_abstract` exists. **`FunctionDecl` has NO `is_abstract`.**
- HIR: `HirTypeDef::Class.is_abstract` exists. **`HirFunction` has NO `is_abstract`.**
- Enforcement: **zero**. `new AbstractClass()` compiles; abstract methods can't be written.

## Scope of work

### 1. AST — abstract on methods
`crates/axle_ast/src/declaration/function.rs`
- Add `pub is_abstract: bool` to `FunctionDecl`.

### 2. Parser — grammar `abstract fn f(params) : T ;`
`crates/axle_parser/src/declarations/structs/mod.rs` (`try_parse_method`)
- Consume optional `Token::Abstract` (alongside the existing `static` handling); thread to
  the function builder.
`crates/axle_parser/src/declarations/functions.rs`
- Add `is_abstract` to `FunctionHeader`; in `build_function_decl`, when `is_abstract` →
  expect `Token::Semicolon` and synthesize an empty `Block` (mirrors the `native` path);
  set `FunctionDecl.is_abstract`.
- Reject contradictions as `ParseError`: `abstract` + `native`, `abstract` + body `{…}`.
- `abstract` is only consumed on the class-member path; a top-level `abstract fn` falls into
  `parse_class_decl` and fails `expect(Class)` (acceptable — note for a later nicer error).

### 3. HIR — flag on the function
`crates/axle_hir/src/program/function.rs`
- Add `pub is_abstract: bool` to `HirFunction`, **with `#[serde(default)]`** (stdlib
  `stdlib_meta.bin` tripwire) and covered by `Default` so the `..Default::default()`
  literal rule (CONV-026) keeps every existing `HirFunction { … }` site compiling
  unchanged.

### 4. Sema lowering — propagate flag, empty body
`crates/axle_sema/src/hir_builder/function/{mod.rs,builder.rs}` (where method `FunctionDecl`
→ `HirFunction`)
- Set `is_abstract` from the AST; keep body empty for abstract methods (no statement
  lowering needed — they are never executed).

### 5. Sema checks (the actual feature) — new E-codes
Allocate from the OOP-adjacent free low range (E0020 is a reserved gap):
- **E0022** — cannot instantiate an abstract class (`new AbstractBiome()`).
- **E0023** — abstract method declared in a non-abstract class (also covers
  `abstract static` / `abstract native` / `abstract async`).
- **E0024** — non-abstract class fails to implement an inherited abstract method.
- **E0025** — a method call statically resolves to an abstract method (no virtual
  dispatch); hint: call it on the concrete subclass type / via the concrete-typed registry.

Wiring:
- `crates/axle_sema/src/error/code.rs` — add the four variants **and** list them in the
  `error_code_wire!(…)` macro (exhaustive; build breaks otherwise).
- `SemanticError::*` named factories + message strings (CONV-008; no inline `format!`).
  Each carries a real `Span` (CONV-024) and a hint (diagnostics rule).
- **E0022**: in `allocation.rs::lower_named_alloc`, after `ty_id` resolves, if
  `program.type_def(ty_id)` is `Class { is_abstract: true, .. }` → emit E0022, return
  `make_error` (skip the alloc). Stdlib handle classes are never abstract → unaffected.
- **E0023**: in `type_def/class.rs::lower_class_members`, when `!decl.is_abstract` and a
  `ClassMember::Method` has `is_abstract` (or abstract+static/native/async) → emit E0023.
- **E0024 + E0025**: a new sema check module `hir_checks/oop/abstract_methods.rs`, run after
  HIR lowering (over the final `HirProgram`, so `HirFunction.is_abstract` is set):
  - **E0024**: for every non-abstract `Class` C, for each abstract method name reachable in
    `base_chain(C)`, assert `resolve_method(C, name)` lands on a **non-abstract** function;
    else E0024 (lists the unimplemented method).
  - **E0025**: walk method-call targets (`HirCallTarget::Method{class, method}`) via
    `HirVisit` (sema-side is allowed, CONV-028); if the resolved `FunctionId` is abstract →
    E0025. This is what makes base-typed calls fail while concrete-typed registry calls
    pass.
  - (Alternatively E0025 can be an inline guard in `method.rs` after `resolution` — the
    resolved `HirFunction` is already in `ctx.program.functions` at that point, as the
    existing `is_static_method()` check proves. The standalone visit pass is preferred for
    one clear ownership of the rule.)

### 6. Codegen — no behavioral change required
An abstract method is an empty-bodied function: `return_policy::emit_default_return`
already terminates it; it is never called (E0025 guarantees it), so DCE drops it. Keeping it
in the `functions` table preserves the write-once/frozen `FunctionId` indexing (CONV-027).
*Optional hardening:* in `functions/emit_body.rs`, when `f.is_abstract`, emit a single
`unreachable`/trap instead of the default return (defensive; reads the stamped flag only →
CONV-001-clean). Decide during impl; default plan = no codegen change.

### 7. Tests (CONV-034 ground truth)
`tests/samples/compile_pass/oop/`
- `abstract_method_override.axle` — `abstract class Biome { abstract fn surface(): i32; }`,
  `class Dirt extends Biome { … override … }`, a registry of concrete-typed fields, call
  `registry.dirt.surface()` → resolves to the override, runs.
`tests/samples/compile_fail/oop/`
- `abstract_instantiate.axle` → E0022.
- `abstract_method_in_concrete_class.axle` → E0023.
- `concrete_missing_override.axle` → E0024.
- `abstract_call_through_base.axle` (`let b : Biome = …; b.surface();`) → E0025.
- Sema invariant in `crates/axle_sema/tests/invariants.rs` if a cross-pass ordering needs
  locking (abstract check runs after lowering).

### 8. Docs (same-commit, CONV-035)
- `.claude/docs/memory/` or the OOP/sema area doc: document static dispatch + abstract
  contract + the four E-codes + the no-virtual-dispatch rationale (why E0025 exists and how
  the concrete-typed registry sidesteps it).
- `.claude/docs/language.md`: `abstract` class/method surface syntax.
- Diagnostics catalogue: register E0022–E0025.

## Definition of done
`cargo fmt --check`, `cargo clippy --workspace -D warnings`, `cargo test --workspace`,
every `tools/check_*.sh`, and `cargo test -p axle_cli --test integration` green; new samples
pass/fail as specified.

## Suggested execution
1. AST + Parser + HIR field (mechanical, compiles green). 2. Sema lowering propagation.
3. E-codes + factories + the three check sites. 4. Tests. 5. Docs.
Delegate the sema checks to `@dev`, the E-code wording to `@diagnostics`, the samples to
`@tests`, and a final `@reviewer` + `@coherence` pass.
