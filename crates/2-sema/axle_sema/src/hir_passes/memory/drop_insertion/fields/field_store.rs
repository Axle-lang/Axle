//! What a store into a field does to the value it displaces.
//!
//! A field is a place that outlives every value it holds: a store ends one
//! generation of the place and begins the next. The generation it begins is
//! released by the next store or, for the last one, by the container's
//! destructor. The generation it ends is decided here, once, in this order:
//!
//! 1. **A local still reads it** (`let old = self.buf` before the store) — the
//!    release is offered to that local, owed at its own block's exit.
//! 2. **Nothing reads it and the field is proven single-owner**
//!    ([`FieldPlan`](fields::field_plan::FieldPlan)) — it is released right
//!    before the store, with the cleanup the destructor uses for that field.
//! 3. **Neither** — it is left alone, for the reason [`Decline`] names. Every
//!    such reason leaks rather than frees on a fact nobody proved.
//!
//! Both releases are filed on the function's one registry, against the field's
//! backing before the store rebinds it, so a reader's release and a reclaim of
//! the same generation cannot both be granted.
//!
//! Entry: the walker at an `Assign` whose target is a field. Exit: at most one
//! release pushed ahead of the store, and the place rebound to what the store
//! places.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::visitor::{self, HirVisit};
use axle_hir::{
    refresh_subtree_ids, CtorDisposition, HirBlock, HirExpr, HirExprKind, HirFunction,
    HirFunctionKind, HirLValue, HirStmt, HirStmtKind, LocalId, TypeId,
};

use crate::hir_builder::synth_dtor::field_cleanup::{field_cleanup_stmt_with_receiver, OwnedField};
use crate::hir_passes::memory::drop_insertion::ledger::release::{
    Backed, FieldReader, ReleasePlan, Withheld,
};
use crate::hir_passes::memory::drop_insertion::program::collectors::lvalue_field_key;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// Which rule says whether a field holds a value before a store.
pub(in super::super) enum FieldStoreRule {
    /// Every function but a constructor: a field holds a value before every
    /// store — except the first store into a container `ctor_inline` spliced
    /// into this body, which is that container's initialisation.
    General {
        /// Locals bound to an allocation `ctor_inline` spliced here.
        inlined_containers: HashSet<LocalId>,
        /// `(container, field index)` pairs already initialised, in walk order.
        initialized: HashSet<(LocalId, u32)>,
    },
    /// A constructor: before a field's first store the slot holds whatever
    /// `zero_init` left, and an elided memset leaves garbage. A store displaces
    /// a value only when an earlier store to the same field sits in the body's
    /// own statement list — one that ran unconditionally and placed that value.
    /// That is what releases a field initialiser the constructor assigns over.
    Constructor {
        /// Fields the body's top-level list has already stored.
        stored: HashSet<(TypeId, u32)>,
    },
}

impl FieldStoreRule {
    /// The rule for `f`.
    pub(in super::super) fn for_function(f: &HirFunction) -> Self {
        if matches!(f.kind, HirFunctionKind::Constructor { .. }) {
            return FieldStoreRule::Constructor {
                stored: HashSet::new(),
            };
        }
        FieldStoreRule::General {
            inlined_containers: inlined_container_locals(&f.body),
            initialized: HashSet::new(),
        }
    }
}

/// Why the value a store displaces is left alone. Every arm leaks it on
/// purpose, and says which purpose.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum Decline {
    /// Whole-program eligibility refused the field: aliased out somewhere, a
    /// store that does not move a unique owner in, a base/derived view, or a
    /// refcounted slot.
    NotEligible,
    /// Re-reading the receiver is not free of effect, so the release cannot
    /// address the object the store does without evaluating it twice.
    ImpureReceiver,
    /// The stored value reads the field, and the release runs first — freeing
    /// it would hand that read a dead block. Refused rather than reordered: the
    /// store's own evaluation order is the front end's.
    ValueReadsField,
    /// Nothing is displaced: the slot holds what `zero_init` left.
    FirstStore,
    /// A constructor store inside a branch or a nested block, where whether an
    /// earlier store ran is not known.
    NotStraightLine,
    /// A constructor store whose receiver is not `self`. The `stored` set names
    /// what **this** object's `zero_init` left unwritten, so a store into
    /// another object's field neither initialises this one nor may be treated
    /// as a move of a value this constructor placed.
    NotSelfReceiver,
}

/// What becomes of a displaced value: released by this statement, or left
/// alone for a reason. A named verdict rather than an `Option`, so a clause
/// that reaches no conclusion does not compile.
enum Verdict {
    /// Boxed because a `HirStmt` is large and the far commoner verdict is the
    /// other one.
    Release(Box<HirStmt>),
    Leave(Decline),
}

/// One store into field `index` of class `origin`: the pieces the verdict on the
/// value it displaces is decided from.
struct FieldStoreSite<'a> {
    receiver: &'a HirExpr,
    value: &'a HirExpr,
    index: u32,
    origin: TypeId,
    span: Span,
}

impl Walker<'_> {
    /// Decide the fate of the value `store` displaces, when `store` writes a
    /// field — see the module.
    pub(in super::super) fn handle_field_store(&mut self, store: &HirExpr, out: &mut Vec<HirStmt>) {
        let HirExprKind::Assign(assign) = &store.kind else {
            return;
        };
        let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = &assign.target
        else {
            return;
        };
        let verdict = self.displaced_value_verdict(FieldStoreSite {
            receiver,
            value: &assign.value,
            index: *index,
            origin: *origin,
            span: store.span,
        });
        let Some(key) = lvalue_field_key(&assign.target) else {
            // A receiver with no shallow root (`a.b.f`) names storage no other
            // spelling resolves to: there is no backing to file against, and
            // nothing a filing could collide with.
            if let Verdict::Release(release) = verdict {
                out.push(*release);
            }
            return;
        };
        let field = Backed::Field(key.0, key.1);
        let readers = self.field_aliases.remove(&key).unwrap_or_default();
        self.releases.withdraw(&field);
        if readers.locals.is_empty() {
            match verdict {
                Verdict::Release(release) => {
                    if self.file_displaced_field_value(field) {
                        out.push(*release);
                    }
                }
                Verdict::Leave(why) => {
                    let displaced = self
                        .releases
                        .withhold(field, Withheld::DisplacedFieldValue(why));
                    self.honour(displaced);
                }
            }
        }
        self.releases.rebind(field);
        self.offer_to_readers(readers.locals);
    }

    /// Offer the value a store abandoned to the locals that still read it.
    ///
    /// Offered, not given: only the first reader's claim is granted. Two locals
    /// reading the same field before the store (`let a = self.f; let b =
    /// self.f;`) reach one buffer, and a per-reader release would free it
    /// twice.
    fn offer_to_readers(&mut self, readers: Vec<FieldReader>) {
        for reader in readers {
            // The release belongs to the reader's **own** block, not to the one
            // the store sits in. Offering it to a reader whose block has already
            // closed would emit the free for a binding the source no longer
            // names, on a path where that block may never have run.
            if !self.scope_is_open(reader.scope) {
                continue;
            }
            // A reader that escapes (moved into a callee, returned) is
            // withheld, and its claim comes back refused — its new owner frees
            // the buffer.
            if self
                .releases
                .claim(Backed::Local(reader.local), ReleasePlan::ByType)
                .is_granted()
            {
                self.register_cleanup_in(reader.local, reader.scope);
            }
        }
    }

    /// The fate of the value a store into `origin`'s field `index` displaces,
    /// under this function's [`FieldStoreRule`].
    fn displaced_value_verdict(&mut self, site: FieldStoreSite<'_>) -> Verdict {
        let FieldStoreSite {
            receiver,
            value,
            index,
            origin,
            span,
        } = site;
        if !is_pure_place(receiver) {
            return Verdict::Leave(Decline::ImpureReceiver);
        }
        let straight_line = self.scopes.len() == 1;
        match &mut self.field_stores {
            FieldStoreRule::General {
                inlined_containers,
                initialized,
            } => {
                if reads_field(value, origin, index) {
                    return Verdict::Leave(Decline::ValueReadsField);
                }
                if let HirExprKind::Local(container) = receiver.kind {
                    if inlined_containers.contains(&container)
                        && initialized.insert((container, index))
                    {
                        return Verdict::Leave(Decline::FirstStore);
                    }
                }
            }
            FieldStoreRule::Constructor { stored } => {
                if !straight_line {
                    return Verdict::Leave(Decline::NotStraightLine);
                }
                // `stored` tracks this object's `zero_init` fields; another
                // object's store must not insert its pair (see `NotSelfReceiver`).
                if !matches!(&receiver.kind, HirExprKind::SelfExpr) {
                    return Verdict::Leave(Decline::NotSelfReceiver);
                }
                if stored.insert((origin, index)) {
                    return Verdict::Leave(Decline::FirstStore);
                }
                if reads_field(value, origin, index) {
                    return Verdict::Leave(Decline::ValueReadsField);
                }
            }
        }
        let Some(plan) = self.field_plan.lookup(origin, index) else {
            return Verdict::Leave(Decline::NotEligible);
        };
        let field = OwnedField {
            index,
            ty: plan.ty.clone(),
            cleanup: plan.cleanup.clone(),
        };
        let mut recv = receiver.clone();
        refresh_subtree_ids(&mut recv, self.ids);
        Verdict::Release(Box::new(field_cleanup_stmt_with_receiver(
            self.ids, recv, origin, span, &field,
        )))
    }
}

/// Whether `expr` reads field `index` of `origin` anywhere inside it.
///
/// Keyed on the `(class, field)` pair rather than on the receiver, so
/// `a.buf = new Buf(b.buf.len)` is refused too. That over-refuses — `b` may be
/// another object — and it is the side to be wrong on: one leaked buffer on a
/// shape nobody writes, against a use-after-free on a shape everybody does.
fn reads_field(expr: &HirExpr, origin: TypeId, index: u32) -> bool {
    struct Scan {
        origin: TypeId,
        index: u32,
        found: bool,
    }
    impl HirVisit for Scan {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = &e.kind {
                if f.origin == self.origin && f.index == self.index {
                    self.found = true;
                }
            }
            visitor::walk_hir_expr(self, e);
        }
    }
    let mut scan = Scan {
        origin,
        index,
        found: false,
    };
    scan.visit_expr(expr);
    scan.found
}

/// `true` when re-reading `expr` has no observable effect — a bare receiver
/// (`self`, a parameter, a local) or a field projection chain of one. A call,
/// an index or a deref is excluded, so the release never evaluates a receiver
/// a second time.
fn is_pure_place(expr: &HirExpr) -> bool {
    if let HirExprKind::Field(fe) | HirExprKind::SafeField(fe) = &expr.kind {
        return is_pure_place(&fe.receiver);
    }
    if let HirExprKind::Cast(c) = &expr.kind {
        return is_pure_place(&c.expr);
    }
    matches!(
        expr.kind,
        HirExprKind::SelfExpr | HirExprKind::Param(_) | HirExprKind::Local(_)
    )
}

/// Locals bound by a `let` whose initialiser is an allocation `ctor_inline`
/// spliced — the inlined containers whose first store per field is their
/// initialisation.
fn inlined_container_locals(block: &HirBlock) -> HashSet<LocalId> {
    struct Collect {
        out: HashSet<LocalId>,
    }
    impl HirVisit for Collect {
        fn visit_stmt(&mut self, s: &HirStmt) {
            if let HirStmtKind::VariableDecl(d) = &s.kind {
                // The two variants that carry a `HirAllocation`, which are the
                // two `ctor_inline` splices at: an arena or shared allocation
                // has its own payload, with no constructor disposition on it.
                if d.init.as_ref().is_some_and(|init| {
                    matches!(
                        &init.kind,
                        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a)
                            if a.ctor == CtorDisposition::InlinedAtSite
                    )
                }) {
                    self.out.insert(d.local);
                }
            }
            visitor::walk_hir_stmt(self, s);
        }
    }
    let mut collect = Collect {
        out: HashSet::new(),
    };
    collect.visit_block(block);
    collect.out
}

#[cfg(test)]
mod tests {
    use axle_hir::{AccessBytes, HirAssignExpr, HirFieldExpr, HirNodeId, HirType, ParamId};

    use super::*;
    use crate::hir_builder::synth_dtor::field_cleanup::FieldCleanup;
    use crate::hir_passes::memory::drop_insertion::fields::field_plan::{FieldPlan, FieldRelease};
    use crate::hir_passes::memory::drop_insertion::ledger::release::FieldReaders;
    use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupScope, ScopeSerial};
    use crate::hir_passes::memory::drop_insertion::program::collectors::PlaceRoot;
    use crate::hir_passes::memory::drop_insertion::test_support::with_field_plan;

    fn holder() -> TypeId {
        TypeId::new(1)
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::new(0, 1), ty, kind)
    }

    fn self_recv() -> HirExpr {
        expr(HirType::heap_owned_class(holder()), HirExprKind::SelfExpr)
    }

    fn local_recv(slot: u32) -> HirExpr {
        expr(
            HirType::heap_owned_class(holder()),
            HirExprKind::Local(LocalId::new(slot)),
        )
    }

    /// A value that does not read the field it is stored into.
    fn other_value() -> HirExpr {
        expr(HirType::String, HirExprKind::Local(LocalId::new(9)))
    }

    /// `receiver.field#0 = value`
    fn store(receiver: HirExpr, value: HirExpr) -> HirExpr {
        expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(receiver),
                    index: 0,
                    origin: holder(),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(value),
            }),
        )
    }

    /// A plan that proves `holder.field#0` single-owner.
    fn eligible() -> FieldPlan {
        FieldPlan::admitting(
            holder(),
            0,
            FieldRelease {
                ty: HirType::String,
                cleanup: FieldCleanup::FreeString,
            },
        )
    }

    fn open_scope(w: &mut Walker<'_>) -> ScopeSerial {
        let serial = w.next_scope_serial;
        w.scopes.push(CleanupScope {
            serial,
            entries: Vec::new(),
        });
        w.next_scope_serial = serial.next();
        serial
    }

    /// How many statements the store splices ahead of itself.
    fn released_before(w: &mut Walker<'_>, store: &HirExpr) -> usize {
        let mut out = Vec::new();
        w.handle_field_store(store, &mut out);
        out.len()
    }

    #[test]
    fn test_field_store_each_store_through_one_place_releases_what_it_displaces() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            assert_eq!(released_before(w, &store(self_recv(), other_value())), 1);
            assert_eq!(
                released_before(w, &store(self_recv(), other_value())),
                1,
                "a second store ends another generation of the place, so its \
                 release is not a repeat of the first"
            );
        });
    }

    #[test]
    fn test_field_store_ineligible_field_releases_nothing() {
        with_field_plan(FieldPlan::default(), |w| {
            open_scope(w);
            assert_eq!(released_before(w, &store(self_recv(), other_value())), 0);
        });
    }

    #[test]
    fn test_field_store_value_reading_the_field_releases_nothing() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            let reads_old = expr(
                HirType::String,
                HirExprKind::Field(HirFieldExpr::new(Box::new(self_recv()), 0, holder())),
            );
            assert_eq!(
                released_before(w, &store(self_recv(), reads_old)),
                0,
                "the release runs before the store, so it would free what the value reads"
            );
        });
    }

    #[test]
    fn test_field_store_value_a_local_still_reads_is_left_to_that_local() {
        with_field_plan(eligible(), |w| {
            let serial = open_scope(w);
            let mut readers = FieldReaders::default();
            readers.locals.push(FieldReader {
                local: LocalId::new(3),
                scope: serial,
            });
            w.field_aliases.insert((PlaceRoot::SelfRecv, 0), readers);
            assert_eq!(
                released_before(w, &store(self_recv(), other_value())),
                0,
                "the old value still has a name: releasing it at the store frees it under that name"
            );
            assert!(w.field_aliases.is_empty());
        });
    }

    #[test]
    fn test_field_store_first_store_into_an_inlined_container_releases_nothing() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = FieldStoreRule::General {
                inlined_containers: HashSet::from([LocalId::new(2)]),
                initialized: HashSet::new(),
            };
            assert_eq!(released_before(w, &store(local_recv(2), other_value())), 0);
            assert_eq!(released_before(w, &store(local_recv(2), other_value())), 1);
        });
    }

    #[test]
    fn test_field_store_constructor_releases_only_after_an_earlier_store() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = FieldStoreRule::Constructor {
                stored: HashSet::new(),
            };
            assert_eq!(
                released_before(w, &store(self_recv(), other_value())),
                0,
                "a constructor's first store displaces whatever zero_init left"
            );
            assert_eq!(
                released_before(w, &store(self_recv(), other_value())),
                1,
                "the decline closed the generation the first store ended, not the \
                 one it began — without the rebind the second store's release is refused"
            );
        });
    }

    #[test]
    fn test_field_store_constructor_store_in_a_nested_block_releases_nothing() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = FieldStoreRule::Constructor {
                stored: HashSet::new(),
            };
            released_before(w, &store(self_recv(), other_value()));
            open_scope(w);
            assert_eq!(
                released_before(w, &store(self_recv(), other_value())),
                0,
                "whether the earlier store ran is not known inside a branch"
            );
        });
    }

    /// A constructor's first store through another object's receiver says
    /// nothing about this object's fields: it neither releases anything nor
    /// marks the pair as stored, so the first store to `self` is still the one
    /// that displaces what `zero_init` left.
    #[test]
    fn test_field_store_constructor_store_through_another_receiver_does_not_mark_the_field() {
        with_field_plan(eligible(), |w| {
            open_scope(w);
            w.field_stores = FieldStoreRule::Constructor {
                stored: HashSet::new(),
            };
            let parent = expr(
                HirType::heap_owned_class(holder()),
                HirExprKind::Param(ParamId::new(1)),
            );
            assert_eq!(
                released_before(w, &store(parent, other_value())),
                0,
                "another object's old field value is not this constructor's to release"
            );
            assert_eq!(
                released_before(w, &store(self_recv(), other_value())),
                0,
                "the self store is the field's first initialisation, not a move"
            );
            assert_eq!(
                released_before(w, &store(self_recv(), other_value())),
                1,
                "only the second self store ends a generation the constructor placed"
            );
        });
    }
}
