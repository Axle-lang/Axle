//! `recv.get(i) ?? d` over a recognised bounded read, lowered without the
//! nullable box.
//!
//! `fault_lower` retargets such a `??` only when a relational proof discharges
//! the callee's fault guard. Every read it cannot prove — a heap's `get(parent)`
//! with no dominating `parent < size()` — keeps the call, and with it the
//! `T | null` aggregate the callee builds and the caller immediately unpicks:
//! an `insertvalue` per return path, a phi over the aggregate, an `extractvalue`
//! of both halves that LLVM does not split back into scalars.
//!
//! The call's value is never wanted as a nullable here. The coalesce already
//! says what happens on each side of the callee's own guard, so this pass writes
//! that out: `if (!<callee's fault guard>) { <callee's happy path> } else { d }`,
//! the guard and the happy path being the accessor's own with the call's actuals
//! substituted. The default stays on the out-of-range arm only, so it runs
//! exactly when the original `??` would have run it.
//!
//! **Soundness.** The receiver and every actual are evaluated in the guard and
//! again in the happy path, so the receiver must be a binding place and each
//! actual a repeatable operand (`HirExpr::is_binding_place`,
//! `HirExpr::is_repeatable_operand`); anything else keeps the generic lowering.
//! The element must be an ownership-free scalar for the reason the retarget's is
//! (an unchecked read handed out as a co-owned value double-frees), and the
//! callee must resolve statically — a trait or indirect call may land on a body
//! the stamp says nothing about.
//!
//! **Non-negative index.** Two lower-bound witnesses are read on the original
//! actual — the clone re-mints its node ids, so neither table can follow it —
//! and either drops the guard's `index < 0` half as dead: the node the range
//! pass filed a proven interval under, and the per-local set the relational
//! self-induction and `index_signedness` build. The second is what reaches a
//! loop counter, whose `i = i + 1` no interval domain can state
//! (`fault_lower` reads the same union, so the two consumers cannot prove
//! different amounts about one read).
//!
//! **Entry**: accessor shapes stamped and `fault_lower` run, so a read it could
//! prove is already the raw access and this sees only the rest. **Exit**: every
//! qualifying `??` is a `Ternary`; no other node changes. The rewritten body is
//! read by the later stamps (`load_abi_attrs`, `access_bytes`, …) exactly as the
//! retargeted ones are, which is why the row sits directly after `fault_lower`.

mod rewrite;
mod shape;

pub(crate) use rewrite::run;
