//! The teardown of an object whose owner is typed by a base class.
//!
//! An owner knows the class it was declared with, not the class of the object
//! it holds: a field, a slot or a `Shared` handle typed `Animal` may hold a
//! `Dog`. Running `Animal`'s destructor there would skip `Dog`'s `drop()` and
//! lose what its fields own. Every base with such a subclass gets one function
//! that asks the object:
//!
//! ```text
//!  __class_teardown$Animal(self)
//!        │
//!        ├─ self is Wolf ? ──► Wolf::__dtor ──► Dog::__dtor ──► Animal::__dtor
//!        ├─ self is Dog  ? ──────────────────► Dog::__dtor ──► Animal::__dtor
//!        └─ otherwise    ──────────────────────────────────► Animal::__dtor
//! ```
//!
//! The deepest classes are asked first, because `is` also accepts the
//! subclasses of what it names. A subclass that adds nothing to release is
//! never asked: the test of the class above it answers for it.
//!
//! Entry: the [`TeardownSet`], before any function is appended. Exit: one
//! [`TeardownByRuntimeClass`] per base an owner may be typed by, which
//! [`super::run`] appends and records in
//! [`axle_hir::program::HirProgram::class_teardown_fns`]. The calls that already
//! know the object's class, a stack object's and a destructor's own chain, go to
//! the destructor directly.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::{CrateId, ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SelfAbiKind;

use axle_hir::expr::{HirExpr, HirExprKind, HirTypeCheck};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTypeDef, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind};

use super::class_crates::ClassCrates;
use super::plan::destructor_on_self;
use super::teardown_set::TeardownSet;

/// The one parameter of the function: the object, as a destructor receives it.
const OBJECT: ParamId = ParamId::new(0);

/// The function that tears down an object known only as a `class`.
pub(super) struct TeardownByRuntimeClass {
    pub(super) class: TypeId,
    class_name: String,
    span: Span,
    /// The crate the class belongs to, which mangles the function's symbol.
    crate_id: CrateId,
    /// The subclasses with something of their own to release, deepest first.
    subclasses: Vec<TypeId>,
}

impl TeardownByRuntimeClass {
    /// One per class an owner may be typed by while the object it holds has more
    /// to release, in id order.
    pub(super) fn of_program(
        program: &HirProgram,
        teardowns: &TeardownSet,
        crates: &ClassCrates,
    ) -> Vec<Self> {
        let mut subclasses_of: BTreeMap<TypeId, Vec<Subclass>> = BTreeMap::new();
        for class in teardowns.classes_with_their_own_release() {
            let bases = TeardownSet::bases_owning_a(program, class);
            for (distance, base) in bases.into_iter().enumerate() {
                let subclass = Subclass { class, distance };
                subclasses_of.entry(base).or_default().push(subclass);
            }
        }
        subclasses_of
            .into_iter()
            .filter_map(|(base, mut subclasses)| {
                let HirTypeDef::Class { name, span, .. } = program.type_def(base) else {
                    return None;
                };
                subclasses.sort_unstable_by_key(|s| (Reverse(s.distance), s.class));
                Some(TeardownByRuntimeClass {
                    class: base,
                    class_name: name.clone(),
                    span: *span,
                    crate_id: crates.crate_of(base),
                    subclasses: subclasses.into_iter().map(|s| s.class).collect(),
                })
            })
            .collect()
    }

    /// The function itself: a chain of type tests over `self`.
    pub(super) fn into_function(self, ids: &mut NodeIdAllocator) -> HirFunction {
        let otherwise = self.destroyed_as(ids, self.class);
        let body = self
            .subclasses
            .iter()
            .rev()
            .fold(otherwise, |rest, subclass| {
                self.asked_before(ids, *subclass, rest)
            });
        HirFunction {
            name: naming::class_teardown(&self.class_name),
            params: vec![HirParameter::self_ptr(self.class, self.span)],
            self_abi: SelfAbiKind::Pointer,
            return_type: HirType::Unit,
            body,
            span: self.span,
            crate_id: self.crate_id,
            ..Default::default()
        }
    }

    /// `if (self is subclass) { subclass::__dtor(self) } else { rest }`.
    fn asked_before(
        &self,
        ids: &mut NodeIdAllocator,
        subclass: TypeId,
        rest: HirBlock,
    ) -> HirBlock {
        let choice = HirIfStmt {
            condition: self.object_is(ids, subclass),
            then_block: self.destroyed_as(ids, subclass),
            else_arm: Some(HirElse::Block(rest)),
        };
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::If(choice), self.span)],
            self.span,
        )
    }

    fn object_is(&self, ids: &mut NodeIdAllocator, subclass: TypeId) -> HirExpr {
        let object = HirExpr::new(
            ids.fresh(),
            self.span,
            HirType::heap_owned_class(self.class),
            HirExprKind::Param(OBJECT),
        );
        let check = HirTypeCheck {
            expr: Box::new(object),
            against: subclass,
        };
        HirExpr::new(
            ids.fresh(),
            self.span,
            HirType::Bool,
            HirExprKind::TypeCheck(check),
        )
    }

    fn destroyed_as(&self, ids: &mut NodeIdAllocator, class: TypeId) -> HirBlock {
        let destroy = destructor_on_self(ids, self.class, OBJECT, class, self.span);
        HirBlock::new(vec![destroy], self.span)
    }
}

/// A subclass, and how many classes sit between it and the base asking.
struct Subclass {
    class: TypeId,
    distance: usize,
}

#[cfg(test)]
#[path = "runtime_class_tests.rs"]
mod tests;
