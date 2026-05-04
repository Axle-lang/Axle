# Axle — Silent limitations & deliberate non-goals

This file catalogues behaviours the compiler currently treats as
"works as designed" even when a careful reader of the code might
expect otherwise. Each entry has a stable identifier so other docs
can point at it instead of re-explaining the same caveat. New
limitations land here when an audit or code review classifies the
shape as informational ("not a bug") rather than actionable.

---

## Bug-numbered (from `.claude/audit/failures/axle_unfinished_audit.md` §5)

### ~~BUG-9~~ — closed: `exception_check::is_covered` is now polymorphic

**Status: closed.** `checks/exception_check.rs` walks the thrown
class's `base` chain via `thrown_name_chain` and matches every
ancestor against the active catch frames + the function's own
`throws` set. `catch (Exception e)` now covers `throw new
IOException(...)` provided `IOException extends Exception` in the
source. Codegen-side dispatch still hits exact class ids — that
asymmetry is harmless because the polymorphism check happens at
sema time, before HIR ever reaches the codegen exception table.

Closed in commit `cd2f3f0`.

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
| L03 | `lambda::check` ignores hits on generic params — tied to the Generics monomorphisation roadmap item | `expr/lambda.rs` |
| L04 | `async_block` always typed `AsyncFuture<Unit>` — tied to the async-block lowering roadmap item | `expr/async_block.rs` |
| L05 | AST `Pointer(T)` always lowers to `HeapOwned<T>` — Pointer semantics question, not a bug | `types/mod.rs` |
| L10 | Spawn methods on stdlib handle classes are rejected — tied to async/concurrency follow-ups | `concurrency/spawn.rs` |
| L11 | `Lambda` / `Import` HirCallTarget → `Unsupported` in codegen — tied to Lambda lowering roadmap item | `calls.rs` |
| L15 | `pointer_wrapper_compatible` accepts `T ↔ HeapOwned<T>` — assignability design question | `assignability.rs` |

6 zones grises restantes, toutes gated sur features plus larges
(Generics, Lambdas, async) ou des décisions de design (Pointer /
pointer-wrapper assignability). 9 entrées initiales (L01, L02,
L06, L07, L08, L09, L13, L16, L17) ont été shipped et retirées
— `git log --grep="(L0[0-9])"` pour les commits.
