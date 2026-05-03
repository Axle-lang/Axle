# Axle — Silent limitations & deliberate non-goals

This file catalogues behaviours the compiler currently treats as
"works as designed" even when a careful reader of the code might
expect otherwise. Each entry has a stable identifier so other docs
can point at it instead of re-explaining the same caveat. New
limitations land here when an audit or code review classifies the
shape as informational ("not a bug") rather than actionable.

---

## Bug-numbered (from `.claude/audit/failures/AUDIT_AXLE.md`)

### BUG-8 — `if_stmt` `else_if` does not propagate the negated condition

`stmt/if_stmt.rs::check` pushes a `bounds_scope` frame around the
`then_block` and propagates the condition into it. The matching
`else_if` arm is lowered via `convert_statement` after the frame
has been popped, so a tightened bound derived from the negated
outer condition (`if !cond1 && cond2`) is never visible inside the
inner `then` body.

This is a missing feature, not a bug — bound-tightening on
negated conditions is intentionally out of scope until a fixpoint
solver lands. Source-level workarounds: rewrite the `else if` as
a nested `if` inside the outer `else`, or hoist the bound check
to the top of the body.

### BUG-9 — `exception_check::is_covered` compares names, not the class hierarchy

`checks/exception_check.rs::is_covered` decides whether a thrown
type is caught by walking the catch list and comparing exact
class-name strings. `catch (Exception e)` therefore does NOT cover
`throw new IOException(...)` even though `IOException extends
Exception` in the source-level hierarchy.

This matches the runtime: `hir_codegen/exceptions/dispatch.rs`
emits a compile-time class-id chain rather than walking a `vtable`
or RTTI table at runtime. Sema and codegen are deliberately
consistent — neither speaks polymorphism. Catch sites must list
every concrete subclass they intend to handle, or use a single
`Throwable` / explicit base catch when the code is willing to
serve as a sink for the whole hierarchy.

Re-open the design when RTTI lands (cf. roadmap "RTTI & Downcast"
under `axle_unfinished_audit.md` §1.4).

### BUG-10 — `function_builder::build` hardcodes `OwnershipKind::Borrowed` on `self`

The implicit `self` parameter that `with_self` injects is always
typed `Borrowed`. A logical destructor wants `Owned` (consume) but
`function::convert_destructor` doesn't go through `with_self` — it
emits a body-only function with a `Unit` return — so no current
caller observes the mismatch. The shape stays as a known
asymmetry: `KindTemplate` has `Free` / `Method` / `Constructor`
but no `Destructor` variant, mirroring the fact that destructors
don't go through the `self`-binding path.

Re-open if a future change starts threading destructors through
`with_self`, or if a method's `self` ownership becomes a
user-visible knob.

---

## Letter-numbered (from `.claude/audit/failures/axle_unfinished_audit.md` §2)

These 15 items are documented "TODO / MVP / limitation" comments
that don't currently surface as user-visible diagnostics.
Tracked here so the silence is explicit; transforming them into
diagnostics is on the roadmap (`remaining.md` §"Limitations
silencieuses").

| ID | Symptom | File |
|---|---|---|
| L01 | `is_covered` (E0005) compares class names; no inheritance walk | `checks/exception_check.rs` |
| L02 | `type_name` does not peel `Nullable` for exception types | `checks/exception_check.rs` |
| L03 | `lambda::check` ignores hits on generic params | `expr/lambda.rs` |
| L04 | `async_block` always typed `AsyncFuture<Unit>` | `expr/async_block.rs` |
| L05 | AST `Pointer(T)` always lowers to `HeapOwned<T>` | `types/mod.rs` |
| L06 | `try_resources` does not push `current_locals` | `stmt/exceptions.rs` |
| L07 | `super_call` does not check it lives inside a child-class method/ctor | `stmt/misc.rs` |
| L08 | `Downcast` rejected by codegen but sema emits `Reinterpret` | `casts.rs` |
| L09 | `pending::range_binary` not specialised for const operands | `stubs.rs` |
| L10 | Spawn methods on stdlib handle classes are rejected | `concurrency/spawn.rs` |
| L11 | `Lambda` / `Import` HirCallTarget → `Unsupported` in codegen | `calls.rs` |
| L13 | `match_expr::Binding` alloca not cleaned up post-arm | `match_expr.rs` |
| L15 | `pointer_wrapper_compatible` accepts `T ↔ HeapOwned<T>` | `assignability.rs` |
| L16 | `free` (stmt/misc) does not type-check for pointer-likeness | `stmt/misc.rs` |
| L17 | `inc_dec` accepts non-numeric operands | `expr/assignment.rs` |

(Numbering skips `L12` / `L14`; carried forward verbatim from the
upstream audit.)
