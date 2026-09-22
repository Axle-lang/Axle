//! The HIR walkers shared by every loop shape: gather the body's
//! candidate accesses + relocation facts, and flip the proven-safe guards
//! to `Elided`. The bound's own invariance proof lives beside it in
//! [`super::bound_invariance`].
//!
//! The for-of and while hoisters differ only in how they recognise the
//! induction variable and its bound; once they have those, the body
//! analysis and the guard rewrite are identical and live here.

use std::collections::{HashMap, HashSet};

use axle_hir::builtins::builtin_writes_caller_memory;
use axle_hir::decision::record;
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_expr_mut, walk_hir_lvalue, walk_hir_lvalue_mut, walk_hir_stmt,
    HirVisit, HirVisitMut,
};
use axle_hir::{
    refresh_subtree_ids, BoundsCheckPolicy, HirBlock, HirBoundsPrecheck, HirCallTarget, HirExpr,
    HirExprKind, HirLValue, HirLenSource, HirStmt, HirStmtKind, LocalId, NodeIdAllocator,
};

use super::keys::{array_key, declared_in_body, field_base, is_mutated, ArrayKey, FieldBase};
use super::{every_iteration, verdict};

/// Finalise a hoist once the loop shape and bound are validated: keep only
/// the arrays that are loop-invariant and live before the loop, flip their
/// `arr[i]` guards to `Elided`, and return one [`HirBoundsPrecheck`] per
/// safe array (each carrying `bound`), in a deterministic order. Returns an
/// empty vec — and flips nothing — when no array survives.
///
/// Each precheck's `receiver` and `bound` are clones of a body access and the
/// loop bound, so both are re-stamped from `ids` to keep node ids unique
/// program-wide (I-SEMA-5).
pub(super) fn commit_hoist(
    induction: LocalId,
    facts: BodyFacts,
    bound: &HirExpr,
    body: &mut HirBlock,
    ids: &mut NodeIdAllocator,
) -> Vec<HirBoundsPrecheck> {
    let safe: HashSet<ArrayKey> = facts
        .indexed
        .keys()
        .copied()
        .filter(|k| !is_mutated(k, &facts.mutated) && !declared_in_body(k, &facts.declared_in_body))
        .collect();
    if safe.is_empty() {
        return Vec::new();
    }
    flip_guards(induction, &safe, body);

    let mut prechecks: Vec<(ArrayKey, Candidate)> = facts
        .indexed
        .into_iter()
        .filter(|(k, _)| safe.contains(k))
        .collect();
    prechecks.sort_by_key(|(k, _)| match k {
        ArrayKey::Local(id) => (0u8, 0u32, *id),
        ArrayKey::Param(id) => (1u8, 0u32, *id),
        ArrayKey::Field { base, index } => {
            let base_id = match base {
                FieldBase::SelfExpr => 0,
                FieldBase::Local(id) | FieldBase::Param(id) => *id,
            };
            (2u8, base_id, *index)
        }
    });
    prechecks
        .into_iter()
        .map(|(_, candidate)| {
            let Candidate {
                mut receiver,
                len_source,
            } = candidate;
            let mut bound = bound.clone();
            refresh_subtree_ids(&mut receiver, ids);
            refresh_subtree_ids(&mut bound, ids);
            HirBoundsPrecheck {
                receiver,
                bound,
                len_source,
            }
        })
        .collect()
}

/// A candidate array: a representative receiver expression for it, plus where
/// that access read its length from. The length source travels with the
/// receiver so the hoisted precheck reads the *same* source as the guard it
/// subsumes — a precheck loading a header the guard would not have loaded reads
/// whatever precedes the buffer.
#[derive(Clone)]
pub(super) struct Candidate {
    pub(super) receiver: HirExpr,
    pub(super) len_source: HirLenSource,
}

/// What a scan of a loop body found: arrays indexed by the induction
/// variable (with a representative receiver), arrays whose length may have
/// changed, locals declared in the body, and whether anything in the body can
/// relocate or release an array buffer behind the hoister's back.
pub(super) struct BodyFacts {
    pub(super) indexed: HashMap<ArrayKey, Candidate>,
    pub(super) mutated: HashSet<ArrayKey>,
    pub(super) declared_in_body: HashSet<u32>,
    /// The body shape that can move an array behind the hoister's back, named
    /// rather than flagged: this is the premise the reader has to make untrue,
    /// and "the body may relocate the array" does not say whether to hoist a
    /// call out or an `await`. The first one found stands for the body — a
    /// second one changes nothing about what has to go.
    pub(super) relocator: Option<&'static str>,
}

/// Walk `body`, collecting the facts a hoist decision needs about the
/// induction variable `induction`.
///
/// Two walks, because they need opposite reaches. The **disqualifiers** — a
/// call, a suspension point, a write to an array binding, a local declared
/// inside — have to be seen wherever they are, including under a branch nobody
/// proved runs: a relocation that only happens sometimes still relocates. The
/// **candidates** are the opposite claim, that an access happens *always*, and
/// [`every_iteration::candidates`] is what establishes it.
pub(super) fn scan_body(induction: LocalId, body: &HirBlock) -> BodyFacts {
    let mut scan = BodyScan {
        facts: BodyFacts {
            indexed: HashMap::new(),
            mutated: HashSet::new(),
            declared_in_body: HashSet::new(),
            relocator: None,
        },
    };
    scan.visit_block(body);
    BodyFacts {
        indexed: every_iteration::candidates(induction, body),
        ..scan.facts
    }
}

/// Flip the guard to `Elided` on every `arr[i]` (read or element store)
/// whose array is in `safe` and whose index is `induction` — the exact
/// accesses [`scan_body`] collected as candidates.
pub(super) fn flip_guards(induction: LocalId, safe: &HashSet<ArrayKey>, body: &mut HirBlock) {
    let mut flip = GuardFlipper { induction, safe };
    flip.visit_block(body);
}

struct BodyScan {
    facts: BodyFacts,
}

impl BodyScan {
    /// Note the body shape that disqualifies the hoist, keeping the first.
    fn note_relocator(&mut self, what: &'static str) {
        self.facts.relocator.get_or_insert(what);
    }
}

impl HirVisit for BodyScan {
    /// Enumerated for the same reason [`BodyScan::visit_expr`] is: a statement
    /// left unclassified leaves `relocator` empty, and the loop is hoisted.
    ///
    /// This pass is scheduled after `drop_insertion`, so a loop body legitimately
    /// contains the cleanup family — and none of those statements holds an
    /// `HirExprKind::Call` for the expression walk to find, only the place they
    /// act on. A destructor is arbitrary user code with a call's full reach, and
    /// a release hands a block back to the allocator, so both are relocators
    /// that the expression walk alone would never see.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                self.facts.declared_in_body.insert(decl.local.0);
            }
            // Runs a user destructor, or releases a block the allocator may
            // hand straight back to the next allocation.
            HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::ReclaimSlot { .. } => {
                self.note_relocator("a release or destructor in the body")
            }
            // A base constructor, invoked with no `Call` node to classify.
            HirStmtKind::SuperCall(_) => self.note_relocator("a constructor call in the body"),
            // Its implicit `close()` on each resource is a user call.
            HirStmtKind::TryResources(_) => self.note_relocator("a resource close in the body"),
            // Everything else reaches an array only through the expressions the
            // walk below visits: the control-flow statements, `Expression`,
            // `Return`, `Throw`, `Block`, `Synchronized`, `Defer` (whose block
            // is walked here even though it runs at scope exit), the bulk
            // element writes, a nested item, and a statement that failed to
            // lower.
            HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }

    /// Enumerated (not `_`) because the default runs the *unsafe* way: an
    /// unclassified kind leaves `relocator` empty, the per-iteration
    /// guard is replaced by one preheader precheck, and an access past the
    /// relocated buffer's end is then unguarded — an out-of-bounds write, not
    /// a lost elision. A new `HirExprKind` must break this match and be
    /// classified, exactly as `loop_arena_scope::checker` enumerates.
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A prefetch reads no value, writes nothing, allocates nothing and
            // runs no user code: there is nothing here to note. Its address
            // expression is reached by the descent like any other child.
            HirExprKind::Prefetch(_) => {}
            // An index reaches nothing that can move an array; whether it is a
            // hoist candidate is decided in `every_iteration`, against the
            // control flow this walk deliberately ignores.
            HirExprKind::Index(_) => {}
            // A call that runs user code can reach an array through an
            // alias and reallocate it. A pure builtin / SIMD op cannot
            // (it computes over values), so it is not counted — this is
            // what lets a loop body call `sortKey` / `compare` and still
            // hoist.
            HirExprKind::Call(c) => {
                if runs_user_code(&c.target) {
                    self.note_relocator("a call to user code in the body");
                }
            }
            // A concurrency op yields a point where another thread / task
            // could reallocate the array — keep the guard.
            // A constructor is an ordinary call: it can reach an array through
            // an alias and reallocate it, exactly as a named call can. Only two
            // dispositions are inert, and for different reasons —
            // `NoConstructor` has nothing to call, and `InlinedAtSite` had its
            // body spliced into *this* block as ordinary statements
            // (`ctor_inline` returns them to the caller, which inserts them
            // beside the allocation), so this same walk sees whatever they do.
            HirExprKind::StackAlloc(a)
            | HirExprKind::HeapAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                if a.ctor.emits_call() {
                    self.note_relocator("a constructor call in the body");
                }
            }
            // The arena tier carries no disposition: it always invokes.
            HirExprKind::ArenaAlloc(_) => self.note_relocator("a constructor call in the body"),
            HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_) => {
                self.note_relocator("a concurrency suspension point in the body")
            }
            // Each releases a heap buffer or can run a user destructor at the
            // last release, which is arbitrary code with the same reach as a
            // call: `ShareOwned` frees the original `own` buffer,
            // `TryUnwrapShared` moves the payload out of the refcount block,
            // and a `RefcountDec` / `WeakDec` hitting zero runs the class
            // `drop()`.
            HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::WeakDec(_) => {
                self.note_relocator("a buffer release in the body, which can run a destructor")
            }
            // `&arr` opens an opaque mutation channel to the array binding.
            HirExprKind::AddrOf(inner) => {
                if let Some(key) = array_key(inner) {
                    self.facts.mutated.insert(key);
                }
            }
            // Nothing here reaches an array binding's backing buffer on its
            // own: literals, place reads, operators, aggregate construction
            // (which allocates a *fresh* buffer), casts, and the closure /
            // refcount-increment nodes that build a value without running one.
            // Their children are reached by `walk_hir_expr` below, so a call
            // nested in any of them is still seen.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Local(id) => {
                self.facts.mutated.insert(ArrayKey::Local(id.0));
            }
            HirLValue::Param(id) => {
                self.facts.mutated.insert(ArrayKey::Param(id.0));
            }
            // Reassigning a field (`self.data = other`) swaps the array.
            HirLValue::Field {
                receiver, index, ..
            } => {
                if let Some(base) = field_base(receiver) {
                    self.facts.mutated.insert(ArrayKey::Field {
                        base,
                        index: *index,
                    });
                }
            }
            // An element store `arr[i] = v` leaves the length untouched, so it
            // disqualifies nothing.
            HirLValue::Index { .. } => {}
            _ => {}
        }
        walk_hir_lvalue(self, lvalue);
    }
}

/// Whether a call target runs arbitrary user code (and so could reallocate
/// an array through an alias). Pure builtins and SIMD ops compute over
/// values and never reach the caller's array bindings, so they are safe in
/// a hoisted loop body.
pub(super) fn runs_user_code(target: &HirCallTarget) -> bool {
    // Read the effect off the SSOT builtin table rather than the `Builtin`
    // spelling: the append-only `BUILTINS` table means a future builtin that
    // writes caller memory (an array relocation) must reach the "runs user
    // code" branch, or an elided bound turns into an OOB.
    match target {
        HirCallTarget::Builtin(id) => builtin_writes_caller_memory(*id),
        HirCallTarget::VectorBuiltin { op, .. } => op.has_side_effect(),
        _ => true,
    }
}

struct GuardFlipper<'a> {
    induction: LocalId,
    safe: &'a HashSet<ArrayKey>,
}

impl GuardFlipper<'_> {
    fn should_elide(&self, receiver: &HirExpr, idx: &HirExpr, check: BoundsCheckPolicy) -> bool {
        matches!(check, BoundsCheckPolicy::Checked)
            && matches!(&idx.kind, HirExprKind::Local(i) if *i == self.induction)
            && array_key(receiver).is_some_and(|k| self.safe.contains(&k))
    }
}

impl HirVisitMut for GuardFlipper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Index(i) = &mut expr.kind {
            let elide = self.should_elide(&i.receiver, &i.idx, i.check);
            if elide {
                i.check = BoundsCheckPolicy::Elided;
            }
            let node = expr.id;
            record(move || verdict::access(node, elide));
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Index {
            receiver,
            idx,
            check,
            ..
        } = lvalue
        {
            let elide = self.should_elide(receiver, idx, *check);
            if elide {
                *check = BoundsCheckPolicy::Elided;
            }
            let node = receiver.id;
            record(move || verdict::access(node, elide));
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArraySize, BuiltinId, FunctionId, HirAssignExpr, HirIndexExpr, HirNodeId,
        HirType, IndexSignedness,
    };

    use super::*;

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    /// A dynamic `i32[]` place — the receiver shape [`array_key`] accepts.
    fn array_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// A loop body of one statement: `arr[i]` read, guard `Checked`, with the
    /// length source under test. `arr` is `Local(0)`, `i` is `Local(1)`.
    fn body_indexing_by(len_source: HirLenSource) -> HirBlock {
        let access = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(array_local(0)),
                idx: Box::new(local(1)),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::Checked,
                len_source,
                bytes: AccessBytes::default(),
            }),
        );
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(access), Span::dummy())],
            Span::dummy(),
        )
    }

    /// The nominal case: an access whose length codegen can read is a
    /// precheck candidate.
    #[test]
    fn test_note_index_stamped_length_is_a_hoist_candidate() {
        let facts = scan_body(LocalId::new(1), &body_indexing_by(HirLenSource::Header));
        assert_eq!(facts.indexed.len(), 1);
    }

    /// The gate: an `Unknown` length source is refused even though every other
    /// clause holds (array-typed receiver, `Checked` guard, index is exactly
    /// the induction variable). Hoisting it would stamp a precheck codegen can
    /// only answer with `HOISTED_PRECHECK_LENGTH_UNSTAMPED` — a compiler abort,
    /// not a missed elision. Without the gate this collects a candidate.
    #[test]
    fn test_note_index_unstamped_length_is_not_a_hoist_candidate() {
        let facts = scan_body(LocalId::new(1), &body_indexing_by(HirLenSource::Unknown));
        assert!(facts.indexed.is_empty());
    }

    /// The same gate on the write path — an element store `arr[i] = v` is
    /// admitted through `visit_lvalue`, and a precheck stamped off one whose
    /// length is unreadable would fail codegen identically.
    #[test]
    fn test_note_index_unstamped_length_element_store_is_not_a_candidate() {
        let store = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(array_local(0)),
                    idx: Box::new(local(1)),
                    idx_signedness: IndexSignedness::default(),
                    check: BoundsCheckPolicy::Checked,
                    len_source: HirLenSource::Unknown,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(int(7)),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(store), Span::dummy())],
            Span::dummy(),
        );
        assert!(scan_body(LocalId::new(1), &body).indexed.is_empty());
    }

    #[test]
    fn builtin_calls_do_not_disqualify_the_loop() {
        assert!(!runs_user_code(&HirCallTarget::Builtin(BuiltinId::new(0))));
        assert!(runs_user_code(&HirCallTarget::Function(FunctionId::new(0))));
    }

    /// The body `arr[i]; refdec(x);` — a `RefcountDec` runs the class `drop()`
    /// on the last release, which is user code with the same reach as a call
    /// and can free the array behind the hoist. Without the classification it
    /// falls through as inert and the loop is hoisted.
    #[test]
    fn test_scan_body_refcount_dec_may_relocate_the_array() {
        let dec = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::RefcountDec {
                nullability: Default::default(),
                class_id: None,
                inner: Box::new(local(2)),
                atomicity: Default::default(),
            },
        );
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts
            .push(HirStmt::new(HirStmtKind::Expression(dec), Span::dummy()));
        let facts = scan_body(LocalId::new(1), &body);
        assert_eq!(
            facts.relocator,
            Some("a buffer release in the body, which can run a destructor"),
            "the refusal has to name the shape, not just report one"
        );
    }

    /// The mirror: an arithmetic body leaves the array where it is, so the
    /// candidate survives and the loop stays hoistable.
    #[test]
    fn test_scan_body_pure_arithmetic_does_not_relocate_the_array() {
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts
            .push(HirStmt::new(HirStmtKind::Expression(int(3)), Span::dummy()));
        let facts = scan_body(LocalId::new(1), &body);
        assert_eq!(facts.relocator, None);
        assert_eq!(facts.indexed.len(), 1);
    }
}
