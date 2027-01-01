//! Whether a call can reach the object one of its arguments was read out of.
//!
//! ```text
//!  pack(from.data, mut out)        `src` is a view of `from.data`
//!                                  may `pack` replace it?   only through what it is given
//!
//!  from   alone, and given to nobody here ───────────────► out of reach
//!  out    a `Buf` too, but alone, another name than
//!         `from`, and no `Buf` lies inside a `Buf` ──────► leads to another object
//! ```
//!
//! An object is reached through an argument and through nothing else: a global holds a
//! constant, and a body that runs code nobody can name is asked apart
//! ([`ViewLife::may_run_unseen_code`](super::view_life::ViewLife::may_run_unseen_code)).
//!
//! Entry: one call site at a time. Exit: the class of the object that stays out of reach.
//! Which way it errs: any doubt answers that the call reaches it — a leak, never a release
//! under a live view.

use std::cell::OnceCell;
use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{Binding, HirExpr};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};

use axle_sema_kernel::dataflow;

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::reach::TypeEdges;

use super::sole_names::SoleNames;

/// The two tables the question reads, built the first time a program asks it.
pub(in crate::hir_passes::memory) struct SeparateObjects<'a> {
    program: &'a HirProgram,
    callees: CalleeReturns<'a>,
    names: OnceCell<SoleNames>,
    types: OnceCell<TypeEdges>,
}

/// A call of `function`, which is given `args`.
#[derive(Clone, Copy)]
pub(in crate::hir_passes::memory) struct CallSite<'e> {
    pub(in crate::hir_passes::memory) function: &'e HirFunction,
    pub(in crate::hir_passes::memory) args: &'e [HirExpr],
}

impl<'a> SeparateObjects<'a> {
    pub(in crate::hir_passes::memory) fn of(
        program: &'a HirProgram,
        callees: CalleeReturns<'a>,
    ) -> Self {
        Self {
            program,
            callees,
            names: OnceCell::new(),
            types: OnceCell::new(),
        }
    }

    /// The class of the object `view` is a field of, when the call cannot reach that
    /// object: a field read (`from.data`), or what an accessor returned (`from.raw()`).
    pub(in crate::hir_passes::memory) fn class_out_of_reach(
        &self,
        site: CallSite<'_>,
        view: &HirExpr,
    ) -> Option<TypeId> {
        if let Some(read) = view.whole_field_read() {
            return self
                .is_out_of_reach(site, &read.receiver, read.origin)
                .then_some(read.origin);
        }
        let owner = self.owner_behind_an_accessor(view)?;
        let class = self.object_class(&owner.ty)?;
        let owns_the_view = !self.holds_another(class, class);
        (owns_the_view && self.is_out_of_reach(site, owner, class)).then_some(class)
    }

    /// The one object a call that returned `view` was given, when the program names every
    /// body it may run: a function value reads what it captured as well.
    fn owner_behind_an_accessor<'e>(&self, view: &'e HirExpr) -> Option<&'e HirExpr> {
        let result = view.produced_by_call()?;
        self.callees.every_body_run_by(&result.call.target)?;
        let mut objects = result
            .call
            .args
            .iter()
            .filter(|arg| arg.ty.may_keep_an_object_alive());
        let owner = objects.next()?;
        objects.next().is_none().then_some(owner)
    }

    /// Whether the call cannot reach the object `holder` is, of class `class`.
    fn is_out_of_reach(&self, site: CallSite<'_>, holder: &HirExpr, class: TypeId) -> bool {
        let holder = self.names().name_of(site.function, holder);
        if holder.is_some_and(|name| self.is_left_out(site, name)) {
            return true;
        }
        site.args.iter().all(|arg| {
            !self.may_lead_to(&arg.ty, class) || self.is_another_object(site, arg, holder, class)
        })
    }

    /// Whether `name` alone leads to its object, and the call is not given it.
    fn is_left_out(&self, site: CallSite<'_>, name: Binding) -> bool {
        let names = self.names();
        let is_given = site
            .args
            .iter()
            .any(|arg| names.name_of(site.function, arg) == Some(name));
        !is_given && names.is_alone(site.function, name)
    }

    /// Whether `arg` is an object of its own, other than `holder`, with no object of
    /// class `class` inside.
    fn is_another_object(
        &self,
        site: CallSite<'_>,
        arg: &HirExpr,
        holder: Option<Binding>,
        class: TypeId,
    ) -> bool {
        let Some(name) = self.names().name_of(site.function, arg) else {
            return false;
        };
        let Some(own_class) = self.object_class(&arg.ty) else {
            return false;
        };
        holder != Some(name)
            && self.names().is_alone(site.function, name)
            && !self.holds_another(own_class, class)
    }

    /// Whether an object of class `outer` may hold one of class `inner`, at any depth.
    fn holds_another(&self, outer: TypeId, inner: TypeId) -> bool {
        self.led_to_from(self.types_held_by(outer)).contains(&inner)
    }

    /// The types of the fields of an object named as a `class`, which may be one of its
    /// subclasses. A base is not held: it is the same object.
    fn types_held_by(&self, class: TypeId) -> Vec<TypeId> {
        let subclasses = self
            .program
            .types
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| self.program.class_extends(*id, class));
        let mut held = Vec::new();
        for level in subclasses.chain(self.program.base_chain(class)) {
            for field in self.program.type_def(level).declared_fields() {
                field.ty.for_each_named_type(&mut |id| held.push(id));
            }
        }
        held
    }

    /// The class of a value that is one object, never null and never counted.
    fn object_class(&self, ty: &HirType) -> Option<TypeId> {
        if ty.is_counted_handle() || matches!(ty, HirType::Nullable(_)) {
            return None;
        }
        let id = ty.peel_class_id()?;
        matches!(self.program.type_def(id), HirTypeDef::Class { .. }).then_some(id)
    }

    /// Whether a value of type `ty` may be, or lead to, an object of class `class`. The
    /// type of a raw address says nothing of what it leads to.
    fn may_lead_to(&self, ty: &HirType, class: TypeId) -> bool {
        let mut named = Vec::new();
        ty.for_each_named_type(&mut |id| named.push(id));
        matches!(ty.peel_nullable(), HirType::Ptr(_)) || self.led_to_from(named).contains(&class)
    }

    fn led_to_from(&self, types: Vec<TypeId>) -> HashSet<TypeId> {
        dataflow::propagate(types, |ty| self.types().types_of(ty).iter().copied())
    }

    fn names(&self) -> &SoleNames {
        self.names
            .get_or_init(|| SoleNames::of(self.program, self.callees))
    }

    fn types(&self) -> &TypeEdges {
        self.types.get_or_init(|| TypeEdges::of(self.program))
    }
}
