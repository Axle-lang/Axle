# axle_codegen_kernel — L0 LLVM IR construction kernel

The low-level, **HIR-agnostic** mechanism on which `axle_codegen` builds
its lowerers. It owns the raw LLVM plumbing a back-end repeats — behind a
small carrier that exposes intention-named operations.

Depends only on `inkwell`. References no HIR / Axle type (`HirProgram`,
`HirExpr`, …) — enforced by `tools/watchdogs/check_l0_purity.sh` (rule R-09) and
`tools/watchdogs/check_layers.sh`.

## What belongs here

**Any LLVM mechanism that names no Axle type.** If a helper in `axle_codegen`
takes inkwell values and returns inkwell values, it is plumbing and it belongs
in this crate — the back-end should be reading stamped HIR fields and choosing
shapes, not re-deriving how to call an intrinsic. The test is mechanical: if
the code would still make sense to a back-end for a different language, move it.

`tools/watchdogs/check_no_burst_builder.sh` protects that boundary: every codegen IR op
goes through this crate's guarded `FnBuilder` (via `cg.ir()`), and a raw
`cg.mcg.builder` use — re-implementing an op this crate already exposes, such
as `extract_value` / `int_add` / `int_compare` / `is_null` — is rejected. The
gate carries fixtures of its own (`tools/watchdogs/test_watchdogs.sh`).

## `unsafe`

`#![deny(unsafe_code)]`, with three audited `#[allow]`s — `builder/gep.rs`,
`builder/flags.rs`, `metadata/distinct.rs` — and no others.

Each covers an operation LLVM offers no safe path to, and each is here rather
than in the back-end for the same reason: the alternative is every call site
re-deriving the same raw plumbing behind its own `// SAFETY:` note.

- **`builder/gep.rs`** — inkwell marks `build_gep` / `build_in_bounds_gep`
  `unsafe` because nothing in the type system keeps the computed address inside
  the allocation. That proof belongs to the caller and **no wrapper can
  discharge it**, so the GEP family stays `unsafe fn` and propagates the
  obligation. What it owns is the mechanism: the block-position guard, the
  `IrError` mapping, one place where the contract is written down.
- **`builder/flags.rs`** — no inkwell constructor builds an `add` carrying both
  `nsw` and `nuw`, so the flag bits are set through `llvm-sys` after the
  instruction is built, guarded by an opcode check.
- **`metadata/distinct.rs`** — a `distinct !{<self>, …}` node needs operand 0
  rewritten in place, which inkwell 0.9 exposes no constructor for.

Centralising `unsafe` is what `unsafe` encapsulation is for; `deny` rather than
`forbid` exists only to make those three `allow`s expressible.

## Modules

- **`builder`** — `FnBuilder<'ctx, 'a>` holds the `Context` + `Builder`
  and exposes `append` / `position` / `br` / `cond_br` / `unreachable` /
  `phi` / `zero_of` / `opaque_ptr_type` / `const_bool` / … The current
  function is derived from the builder's insert block, so acquiring one
  (`cg.ir()`) is cheap and infallible. `IrError` is either an inkwell
  `BuilderError` or a `Shape(&'static str)` structural violation. The
  invalid-IR shapes only `module.verify()` would reject downstream are
  refused up front as `Shape` errors in every build profile: an empty φ, a
  type-mismatched φ, a φ naming one predecessor twice with two different
  values, and any second terminator (`br` / `cond_br` / `ret` / `switch` /
  `unreachable` on an already-terminated block). Both φ builders — the
  one-shot `phi` and the two-phase `PhiSeal` — report a given malformation
  in the same words. The free
  `expect_int` / `expect_float` / `expect_ptr` / `expect_struct` /
  `expect_vector` downcasts are the `IrResult` alternative to inkwell's
  panicking `into_*_value()` — the caller states its operand-kind
  invariant and a mismatch surfaces as the named `Shape` error.

- **`builtins`** — `BuiltinDispatcher<C, A, V, E>`, the generic id →
  (arity, lowering) router. A back-end `register`s each builtin with an
  `Arity` contract and a `fn(&mut C, &[A]) -> Result<V, E>` lowering, then
  `dispatch`es a call: the kernel validates the argument count and routes
  to the lowering, or hands the caller a shaped error (`on_arity_err` /
  `on_unknown`). Generic over carrier / arg / value / error, so it names
  no HIR / Axle type. Collapses a back-end's parallel arity-check and
  dispatch string-compare chains into one declarative registration.

- **`diamond`** — `Diamond::seal` joins a 2-way control-flow diamond with
  a φ, handling both-live / one-live / both-dead shapes. Decoupled from
  any HIR carrier: the caller lowers each branch (reading the HIR) and
  hands in the resulting `(value, exit_block)` pairs.

- **`builder::Abi64Encoding`** — how one value crosses a uniform `i64` ABI
  slot (a width plus an extension rule, a float bit pattern, a pointer, or a
  boxed aggregate whose address travels). `widen_to_abi64` and
  `narrow_from_abi64` are two projections of that **one** value, so the two
  directions cannot drift apart — a corruption that would otherwise cross a
  thread boundary and surface far from its cause. The back-end owns the
  projection from its own types onto the encodings, and owns the box for the
  `Boxed` encoding.

- **`builder::IntWrapFlags`** — an integer addition carrying exactly the
  no-wrap flags requested (`int_add_flags`), including the both-flags form
  inkwell has no constructor for.

- **`builder::type_size_i64` / `type_align_i64`** — the ABI measures as `i64`
  SSA operands, normalised once. The value counterpart of `AbiLayout`, which
  answers the same question as a Rust `u64` for a compile-time operand.

- **`attr_plan`** — `FnAttrPlan`, one function's LLVM attribute set as
  comparable data. The back-end derives a plan (pure, `PartialEq`, testable by
  plan equality without an LLVM context); `apply_fn_plan` is the single site
  that attaches it, and the one that refuses an operand LLVM would reject (a
  malformed `align`, a slot past the function's arity).

- **`emit`** — `verify_and_write`, the one place either codegen crate names
  `TargetMachine::write_to_file`. It verifies the module and *then* writes it,
  and returns the two durations rather than letting a caller run one without
  the other: `write_to_file` accepts an invalid module, writes an object the
  linker takes, and the build stays green until the program does not.
  `tools/watchdogs/check_object_emit_is_confined.sh` gates the call, because a
  rule about verifying has nothing to grep — the path that skipped it is the
  path with no `verify` line to find.

- **`units`** — `emit_units`, the thread + `Context` mechanism behind building
  one program as several object files. Each worker gets its own `Context`
  (LLVM's is not `Send`, so no `Module` may cross a thread), the caller's
  closure owns everything in between, and results come back **in unit order**
  whatever order the workers finish in — the link line is a function of the
  partition, not of the scheduler. Every failing unit is collected rather than
  raced, and a worker that unwinds is reported by index instead of leaving the
  build one object short. What a unit *is*, and which functions it holds, is
  the back-end's decision.

- **`globals`** — `get_or_define_tls_global` and `GlobalScope`
  (`Module` / `BinaryOwner` / `BinaryImport`): whether a module-scope global is
  private to this module or one slot the whole binary shares, plus the
  local-exec TLS model the two binary-wide scopes pin. The distinction only
  bites for *state* — an allocator cursor, a hash key — where two `internal`
  copies agree on the symbol and disagree on the storage.

- **`scoped_cache`** — `ScopedCacheSet`, which invalidates a group of value
  caches by the scope each one declares (`BlockScoped` / `FnScoped` wrappers,
  transparent by `Deref`). `live_entries()` is what makes a flush test honest:
  a cache missing from the registration contributes nothing to the count, so
  the seeded-before assertion fails and names the omission.

## Consumers

`axle_codegen` reaches this crate through `ProgramCodegen::ir()` and maps
`IrError` back to `CodegenError` via one `From` impl (structural
violations render through `error::msg::ir_shape_violation`). The decision
of *what* to emit — reading the HIR — stays in `axle_codegen`; this crate
only assembles the IR it is told to.
