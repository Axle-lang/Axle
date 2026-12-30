//! Whether a field holds a value before a store: the rule the field overwrite
//! reclaim asks before it decides what a store displaces.
//!
//! Entry: the function being walked, then each field store in walk order.
//! Exit: per store, whether it displaces a value or the [`Decline`] that says
//! why not; the rule records the store after the reclaim has asked.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::{CtorDisposition, FieldSlot, HirFunctionKind};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;

use super::decline::Decline;

/// Whether the fields the base classes declare hold a value yet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum BaseFields {
    /// No `super(..)` is known to have run: a call in a branch may have written them.
    MayHoldAValue,
    /// `super(..)` completed as a statement of the body's own list. Each one holds what the
    /// base constructor stored, or the null of a zeroed object, which a release skips: the
    /// zero-fill is dropped only when the base constructor writes every field it declares.
    Built,
}

/// Which rule says whether a field holds a value before a store.
pub(in super::super) enum FieldStoreRule {
    /// Every function but a constructor: a field holds a value before every
    /// store — except the first store into a container `ctor_inline` spliced
    /// into this body, which is that container's initialisation.
    General {
        /// Locals bound to an allocation `ctor_inline` spliced here.
        inlined_containers: HashSet<LocalId>,
        /// `(container, field index)` pairs already initialised, in walk order.
        initialized: HashSet<(LocalId, FieldIndex)>,
    },
    /// A constructor: before a field's first store the slot holds whatever
    /// `zero_init` left, and an elided memset leaves garbage. A store displaces
    /// a value only when an earlier store to the same field sits in the body's
    /// own statement list — one that ran unconditionally and placed that value.
    /// That is what releases a field initialiser the constructor assigns over.
    ///
    /// A first store displaces nothing only when no store at all reached the
    /// field before it: not one in a branch, and not the base constructor's,
    /// which writes the fields a base class declares. Once `super(..)` completed,
    /// a store into one of those displaces what it left there.
    ///
    /// An object the constructor is given follows the rule of the other functions: it
    /// was evaluated before this one existed, so it is another object.
    Constructor {
        /// The class the constructor builds; a field another class declares is
        /// a base field, which [`BaseFields`] answers for.
        class: TypeId,
        /// What `super(..)` is known to have done to the base classes' fields.
        base_fields: BaseFields,
        /// Fields the body's top-level list has already stored.
        stored: HashSet<FieldSlot>,
        /// Fields any store of `self` has reached, in whatever position.
        reached: HashSet<FieldSlot>,
    },
}

impl FieldStoreRule {
    /// The rule for `f`.
    pub(in super::super) fn for_function(f: &HirFunction) -> Self {
        if let HirFunctionKind::Constructor { class, .. } = f.kind {
            return FieldStoreRule::Constructor {
                class,
                base_fields: BaseFields::MayHoldAValue,
                stored: HashSet::new(),
                reached: HashSet::new(),
            };
        }
        FieldStoreRule::General {
            inlined_containers: inlined_container_locals(&f.body),
            initialized: HashSet::new(),
        }
    }

    /// Whether a store into field `index` of `origin` through `receiver`
    /// displaces a value the slot holds, or why not. Asks; records nothing, so
    /// a caller deciding before the store runs sees the slot as it is.
    ///
    /// `straight_line` says the store sits in the body's own statement list.
    pub(in super::super) fn displaced_by(
        &self,
        receiver: &HirExpr,
        origin: TypeId,
        index: FieldIndex,
        straight_line: bool,
    ) -> Result<(), Decline> {
        match self {
            FieldStoreRule::General {
                inlined_containers,
                initialized,
            } => match spliced_container(receiver) {
                Some(container)
                    if inlined_containers.contains(&container)
                        && !initialized.contains(&(container, index)) =>
                {
                    Err(Decline::FirstStore)
                }
                Some(_) | None => Ok(()),
            },
            FieldStoreRule::Constructor {
                class,
                base_fields,
                stored,
                reached,
            } => {
                let field = FieldSlot { origin, index };
                let is_of_a_base = origin != *class;
                let base_wrote_it = is_of_a_base && *base_fields == BaseFields::Built;
                if receiver.peel_casts().reads_param().is_some() {
                    Ok(())
                } else if !straight_line {
                    Err(Decline::NotStraightLine)
                } else if !matches!(receiver.kind, HirExprKind::SelfExpr) {
                    // `stored` tracks this object's `zero_init` fields; another
                    // object's store must not count (see `NotSelfReceiver`).
                    Err(Decline::NotSelfReceiver)
                } else if base_wrote_it || stored.contains(&field) {
                    Ok(())
                } else if is_of_a_base || reached.contains(&field) {
                    Err(Decline::EarlierWriteUnplaced)
                } else {
                    Err(Decline::FirstStore)
                }
            }
        }
    }

    /// Record that `super(..)` completed, as a statement of the body's own list: a call
    /// the body may have skipped proves nothing.
    pub(in super::super) fn record_base_built(&mut self) {
        match self {
            FieldStoreRule::Constructor { base_fields, .. } => *base_fields = BaseFields::Built,
            FieldStoreRule::General { .. } => {}
        }
    }

    /// Record that the store into field `index` through `receiver` ran: from
    /// here on the slot holds the value it placed.
    pub(in super::super) fn record_store(
        &mut self,
        receiver: &HirExpr,
        origin: TypeId,
        index: FieldIndex,
        straight_line: bool,
    ) {
        match self {
            FieldStoreRule::General {
                inlined_containers,
                initialized,
            } => {
                if let Some(container) = spliced_container(receiver) {
                    if inlined_containers.contains(&container) {
                        initialized.insert((container, index));
                    }
                }
            }
            FieldStoreRule::Constructor {
                stored, reached, ..
            } => {
                if !matches!(receiver.kind, HirExprKind::SelfExpr) {
                    return;
                }
                reached.insert(FieldSlot { origin, index });
                if straight_line {
                    stored.insert(FieldSlot { origin, index });
                }
            }
        }
    }
}

/// The local a store's receiver names, seen through a `Shared<T>` payload view:
/// the container a spliced constructor may still be filling.
fn spliced_container(receiver: &HirExpr) -> Option<LocalId> {
    match &receiver.kind {
        HirExprKind::Local(container) => Some(*container),
        HirExprKind::Cast(cast) => spliced_container(&cast.expr),
        _ => None,
    }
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
                // A spliced container is one on whichever tier it landed: the
                // promotion to the arena keeps the disposition, and the first
                // store per field is still its initialisation.
                if d.init.as_ref().is_some_and(|init| {
                    init.alloc_ctor_disposition() == Some(CtorDisposition::InlinedAtSite)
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
