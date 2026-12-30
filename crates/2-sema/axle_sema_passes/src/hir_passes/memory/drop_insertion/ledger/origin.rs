//! Where the storage a binding reaches came from — the one table that answers it,
//! and the first thing the release door states.
//!
//! The kernel's ledger grants a release only against a backing whose [`Origin`]
//! somebody stated; a claim on storage nobody vouched for is `Claim::Unproven` and
//! files nothing. This is where that statement is made, reached by every producer
//! that files through `ledger::release`, so "did this body obtain this storage"
//! has one answer for a dynamic `T[]`, an owned object, a `Weak<T>` slot, an
//! owning enum value and a handle alike.
//!
//! Acquired: an allocation made here ([`Premises::provenance_of`] — a stack or
//! arena `new`, a `Shared` recovery, a `downgrade`, an enum constructor, a
//! closure literal, an awaited result whose launch is proven to hand it over);
//! a call proven to hand back solely-owned storage (the `returns_fresh`
//! verdict, or a native minting a stdlib handle no shim can hand back
//! borrowed and did not hand back an argument — `stdlib_opaque_returns`,
//! `stdlib_returned_arguments`); an `own` parameter's entry binding.
//!
//! A projection out of a container is **held** — the container releases it,
//! a name here claims it only to say so.
//!
//! Everything else (a borrowed parameter, a global, a call nothing proves)
//! originates nothing, so the claim comes back unproven, erring towards
//! leaking.
//!
//! Entry: the initialiser as the author wrote it, transparent wrappers included.
//! Exit: an [`Origin`], or `None`.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, StorageOrigin};

use axle_sema_facts::ownership::literal_block::block_tail_binding_init;
use axle_sema_facts::ownership::provenance::Premises;
use axle_sema_ownership::ledger::Origin;

use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::LiteralSources;
use crate::hir_passes::memory::drop_insertion::program::collectors::peel_to_backed;
use crate::hir_passes::memory::drop_insertion::walk::branch_owner::BranchOwnership;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// What this body knows when it asks whether a struct literal takes a
    /// value over.
    pub(in super::super) fn literal_sources(&self) -> LiteralSources<'_> {
        LiteralSources {
            temps: &self.sole_use_temps,
            callees: self.callee_returns(),
        }
    }

    /// Where the storage `local` is initialised with came from, or `None` when
    /// nothing says: a borrowed parameter, a global, a call nothing proves.
    pub(super) fn origin_of(&self, local: LocalId, init: Option<&HirExpr>) -> Option<Origin> {
        match self.adopted_params.contains(&local) {
            true => Some(Origin::Acquired),
            false => self.origin_of_value(init?),
        }
    }

    /// `true` when this frame is the sole owner of what `value` names — the
    /// stamp [`axle_hir::stmt::HirThrowStmt::value_owned`] carries.
    ///
    /// A name answers through the ledger, and needs **both** halves: the frame
    /// must hold the release, and must have [`Origin::Acquired`] it. Holding
    /// alone is not ownership — `let b = h.exc;` is filed against the field's
    /// backing so the reclaim can reach it, and the container's destructor
    /// releases the same object, so a throw that gave it away would free it
    /// twice. A borrowed parameter and a `catch` binding hold no release at
    /// all.
    ///
    /// A value with no name answers through its own provenance: an allocation
    /// made here, or a call proven to hand storage over.
    pub(in super::super) fn thrown_value_is_owned_here(&self, value: &HirExpr) -> bool {
        match peel_to_backed(value, self.self_param) {
            Some(name) => {
                self.releases.holds_release(&name)
                    && self.releases.origin(&name) == Some(Origin::Acquired)
            }
            None => self.origin_of_value(value) == Some(Origin::Acquired),
        }
    }

    /// [`Self::origin_of`] asked of a value with no name to it.
    ///
    /// A block whose tail is a name it declared (an array literal binding its
    /// buffer to a temp) is asked through that name's own initialiser.
    fn origin_of_value(&self, value: &HirExpr) -> Option<Origin> {
        if let Some(bound) = block_tail_binding_init(value) {
            return self.origin_of_value(bound);
        }

        let acquired = |proven: bool| proven.then_some(Origin::Acquired);
        let made = value.peel_transparent();
        match made.storage_origin() {
            StorageOrigin::Object(_)
            | StorageOrigin::FrameObject
            | StorageOrigin::SharedObject
            | StorageOrigin::Unshared
            | StorageOrigin::WeakShare
            | StorageOrigin::Environment
            | StorageOrigin::ZeroedBuffer
            | StorageOrigin::ArrayLiteral(_)
            | StorageOrigin::ArrayRepeat
            | StorageOrigin::ArrayConcat
            | StorageOrigin::StringConcat
            | StorageOrigin::EnumLiteral(_) => Some(Origin::Acquired),

            StorageOrigin::Projection => Some(Origin::Held),

            StorageOrigin::StructLiteral(_) => {
                acquired(self.literal_sources().provenance_of(made).owes_a_release())
            }
            StorageOrigin::Branch => acquired(self.branch_is_made_here(made)),
            StorageOrigin::Call(_) | StorageOrigin::Awaited => {
                acquired(self.result_is_handed_over(value))
            }

            StorageOrigin::ShareOfOwned
            | StorageOrigin::Launch
            | StorageOrigin::TupleLiteral
            | StorageOrigin::Block(_)
            | StorageOrigin::Cast
            | StorageOrigin::Null
            | StorageOrigin::StringLiteral
            | StorageOrigin::LocalRead(_)
            | StorageOrigin::ParamRead(_)
            | StorageOrigin::OtherRead
            | StorageOrigin::NoStorage => None,
        }
    }

    /// `true` when every arm of `branch` yields storage of this body, all of it
    /// in one tier: what a single release can serve.
    fn branch_is_made_here(&self, branch: &HirExpr) -> bool {
        self.literal_sources()
            .provenance_of(branch)
            .owes_a_release()
            || self.branch_ownership(branch) != BranchOwnership::Unowned
            || self.every_branch_makes_its_value(branch)
    }

    /// `true` when `branch` yields a struct or an enum value, and each arm that
    /// yields one made it.
    ///
    /// Such a value lies in the slot of its binding, so no tier is asked of it:
    /// the release frees what its fields hold, whichever arm filled them.
    fn every_branch_makes_its_value(&self, branch: &HirExpr) -> bool {
        self.tables.is_owning_value(&branch.ty)
            && branch
                .value_leaves_through_casts()
                .into_iter()
                .filter(|arm| !arm.leaves_join())
                .all(|arm| self.origin_of_value(arm) == Some(Origin::Acquired))
    }

    /// `true` when `result`, of a call or of a wait, is proven to belong to
    /// whoever receives it. An unproven one may be an alias its real owner
    /// releases.
    fn result_is_handed_over(&self, result: &HirExpr) -> bool {
        let proven = match result.awaited_future() {
            Some(_) => self.awaited.awaited_owned(result),
            None => {
                self.callee_returns().hands_over_value(result) || self.native_mints_handle(result)
            }
        };
        proven || self.call_returns_owned_closure(Some(result))
    }

    /// `true` when `result` is a call of a bodiless shim handing back a stdlib handle
    /// class — a registry index the runtime minted for this call. A stdlib
    /// function whose result it did not mint is excluded: one returning a
    /// field of its receiver (`stdlib_opaque_returns`), and one returning an
    /// argument whole, a fluent setter's receiver (`stdlib_returned_arguments`),
    /// the fact the result-alias reading of the same call states. Counting
    /// either as minted would give a handle already owned a second releaser.
    ///
    /// Asked of the **call's** type, which is where a class return carries its
    /// `own` wrapper: `srv.accept() : Socket` reaches here as `own Socket`
    /// while the local binding it is declared `Socket`, so the question is
    /// which class a single holder owns and not how the type is spelled.
    fn native_mints_handle(&self, result: &HirExpr) -> bool {
        let StorageOrigin::Call(call) = result.peel_transparent().storage_origin() else {
            return false;
        };
        let tables = &self.tables;
        let is_handle = result
            .ty
            .sole_owned_class_id()
            .is_some_and(|class| tables.handle_teardowns.contains_key(&class));

        is_handle
            && tables
                .exit_retention
                .facts
                .resolve(&call.target)
                .is_some_and(|native| {
                    tables.native_fns.contains(&native)
                        && !tables.unminted_returns.contains(&native)
                })
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::{FieldIndex, VariantIndex};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::{
        CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFieldExpr, HirNullCoalesce,
    };

    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::{local_operand, Fixture};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `local.field`, a read out of a container: the container releases what it
    /// reads, so the read is not this body's to free.
    fn field_read_of(local: LocalId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(local_operand(local)),
                index: FieldIndex::new(0),
                origin: TypeId::new(1),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        )
    }

    /// A call to function 0 that no table proves hands storage over.
    fn unproven_call() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: sp(),
                effect: CallEffect::default(),
            }),
        )
    }

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I64, kind)
    }

    /// `{ let t = value; t }`, the shape an array literal is lowered to. The
    /// name is `depth`'s own: no two bindings of a function share one.
    fn block_binding(value: HirExpr, depth: u32) -> HirExpr {
        const FIRST_TEMP: u32 = 40;
        let temp = LocalId::new(FIRST_TEMP + depth);
        let declared = HirVariableDecl {
            local: temp,
            name: "t".into(),
            ty: value.ty.clone(),
            init: Some(value),
            mutability: Mutability::Mutable,
        };
        let declaration = HirStmt::new(HirStmtKind::VariableDecl(declared), sp());
        let mut block = HirBlock::new(vec![declaration], sp());
        block.result = Some(Box::new(local_operand(temp)));
        node(HirExprKind::Block(Box::new(block)))
    }

    fn enum_of(payload: Vec<HirExpr>) -> HirExpr {
        node(HirExprKind::EnumCtor {
            enum_ty: TypeId::new(1),
            variant_index: VariantIndex::new(0),
            discriminant: 0,
            payload,
        })
    }

    fn choice(present: HirExpr, fallback: HirExpr) -> HirExpr {
        node(HirExprKind::NullCoalesce(HirNullCoalesce {
            lhs: Box::new(present),
            rhs: Box::new(fallback),
            branchless: false,
        }))
    }

    /// Every shape a bare walker can judge, with where its storage came from.
    fn shapes() -> Vec<(&'static str, HirExpr, Option<Origin>)> {
        let made = || node(HirExprKind::ArrayInit(Vec::new()));
        vec![
            ("an array made here", made(), Some(Origin::Acquired)),
            ("an enum value", enum_of(Vec::new()), Some(Origin::Acquired)),
            (
                "a field",
                field_read_of(LocalId::new(1)),
                Some(Origin::Held),
            ),
            ("a name", local_operand(LocalId::new(1)), None),
            ("an unproven call", unproven_call(), None),
            ("null", node(HirExprKind::NullLiteral), None),
            ("a scalar", node(HirExprKind::IntLiteral(1)), None),
            (
                "fresh ?? borrowed",
                choice(made(), local_operand(LocalId::new(1))),
                None,
            ),
            (
                "fresh ?? held",
                choice(made(), field_read_of(LocalId::new(1))),
                None,
            ),
        ]
    }

    /// The answer is the storage's: a name declared around it, one block deep or
    /// three, changes nothing.
    #[test]
    fn test_origin_of_every_shape_survives_the_blocks_around_it() {
        let mut fx = Fixture::new();
        let w = fx.walker();
        for (shape, mut value, origin) in shapes() {
            for depth in 0..4 {
                let found = w.origin_of(LocalId::new(0), Some(&value));
                assert_eq!(found, origin, "{shape} under {depth} blocks");
                value = block_binding(value, depth);
            }
        }
    }

    /// An adopted parameter was transferred by the caller, whatever its entry
    /// binding reads.
    #[test]
    fn test_origin_of_an_adopted_parameter_is_acquired_whatever_it_reads() {
        const PARAM: LocalId = LocalId::new(0);
        let mut fx = Fixture::new();
        let mut w = fx.walker();
        w.adopted_params.insert(PARAM);
        for (shape, value, _) in shapes() {
            assert_eq!(
                w.origin_of(PARAM, Some(&value)),
                Some(Origin::Acquired),
                "{shape}"
            );
        }
        assert_eq!(w.origin_of(PARAM, None), Some(Origin::Acquired));
    }

    #[test]
    fn test_origin_of_a_name_with_no_initialiser_is_none() {
        let mut fx = Fixture::new();
        assert_eq!(fx.walker().origin_of(LocalId::new(0), None), None);
    }

    /// A thrown value with no name leaves with its frame's ownership only when
    /// the frame acquired it: one a container holds stays the container's.
    #[test]
    fn test_thrown_value_is_owned_only_when_acquired() {
        let mut fx = Fixture::new();
        let w = fx.walker();
        assert!(w.thrown_value_is_owned_here(&enum_of(Vec::new())));
        assert!(!w.thrown_value_is_owned_here(&unproven_call()));
        assert!(!w.thrown_value_is_owned_here(&field_read_of(LocalId::new(1))));
    }
}
