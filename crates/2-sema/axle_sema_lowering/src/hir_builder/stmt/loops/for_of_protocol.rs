//! Which iteration protocol a `for-of` iterable's type speaks.
//!
//! # Pipeline role
//!
//! Entry: the already-lowered iterable's type. Exit: the protocol its class
//! declares, or `None` — the caller then leaves the loop to the `Range` path,
//! whose check refuses what is not a range with the diagnostic that names the
//! protocols.
//!
//! A protocol is recognised by the **methods the class declares and their
//! shapes** — arity, the `i64` slot parameter, the return type — through the
//! method tables registered before any body is lowered, so a loop written above
//! the class it iterates is recognised. A same-named method of another shape
//! (`next(self, k : i32)`), a `static` one, or one private to its class is not
//! a protocol method: recognising it would hand the loop a call that cannot be
//! made.
//!
//! The rule is structural, the way a `<T: Bound>` check is, and carries its
//! limit: a method a class has only through a **trait default** body is not in
//! its method table, so a class that relies on one for the protocol is not
//! recognised.
//!
//! A trait-typed receiver is not recognised: its calls dispatch through the
//! contract, which cannot name the element type the trait parameter stands for.
//! A `T | null` or a weak handle is not recognised either: the calls the loop
//! writes would be made on a receiver that may not be there.

use axle_hir_core::ids::TypeId;
use axle_hir_core::naming::{ELEMENT_AT_METHOD, HAS_NEXT_METHOD, NEXT_METHOD, NEXT_SLOT_METHOD};
use axle_hir_core::ty::HirType;

use axle_ast::declaration::Visibility;
use axle_hir::program::HirFunction;

use crate::hir_builder::ctx::LowerCtx;

/// How a type is walked by `for (x of it)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IterationProtocol {
    /// `hasNext() : bool` guards each `next() : T`.
    Iterator,
    /// `nextSlot(start) : i64` finds the first live slot at or after `start`, and
    /// `elementAt(slot) : T` reads it.
    ///
    /// Search and read are two calls over an integer rather than one cursor
    /// object, so a loop over a collection allocates no iterator object: the
    /// whole walk is a counter and two calls on the collection itself.
    SlotCursor,
}

/// What a protocol method returns.
#[derive(Clone, Copy)]
enum Returns {
    Bool,
    Slot,
    /// Any value: the element the loop binds.
    Element,
}

/// Whether a protocol method takes the `i64` slot after its receiver.
#[derive(Clone, Copy)]
enum TakesSlot {
    No,
    Yes,
}

/// The shape one protocol method must have: its name, whether it takes the
/// `i64` slot, and what it returns.
struct MethodShape {
    name: &'static str,
    takes_slot: TakesSlot,
    returns: Returns,
}

impl MethodShape {
    const HAS_NEXT: Self = Self {
        name: HAS_NEXT_METHOD,
        takes_slot: TakesSlot::No,
        returns: Returns::Bool,
    };
    const NEXT: Self = Self {
        name: NEXT_METHOD,
        takes_slot: TakesSlot::No,
        returns: Returns::Element,
    };
    const NEXT_SLOT: Self = Self {
        name: NEXT_SLOT_METHOD,
        takes_slot: TakesSlot::Yes,
        returns: Returns::Slot,
    };
    const ELEMENT_AT: Self = Self {
        name: ELEMENT_AT_METHOD,
        takes_slot: TakesSlot::Yes,
        returns: Returns::Element,
    };

    /// `true` when `class`, or a base of it, declares a method of this name
    /// with this shape that the loop's site can call.
    fn is_declared_by(&self, ctx: &LowerCtx, class: TypeId) -> bool {
        ctx.program.base_chain(class).any(|ancestor| {
            ctx.naming
                .sigs
                .method_overloads(ancestor, self.name)
                .is_some_and(|entries| {
                    entries.iter().any(|entry| {
                        entry.visibility != Visibility::Private
                            && ctx
                                .program
                                .try_function(entry.function)
                                .is_some_and(|f| self.admits(f))
                    })
                })
        })
    }

    /// Whether `function` has the shape: an instance method (`self` plus the
    /// optional slot) returning what the protocol reads.
    fn admits(&self, function: &HirFunction) -> bool {
        let takes_slot = matches!(self.takes_slot, TakesSlot::Yes);
        let params_fit = !function.kind.is_static_method()
            && function.params.len() == 1 + usize::from(takes_slot)
            && (!takes_slot || function.params.get(1).is_some_and(|p| p.ty == HirType::I64));
        params_fit
            && match self.returns {
                Returns::Bool => function.return_type == HirType::Bool,
                Returns::Slot => function.return_type == HirType::I64,
                Returns::Element => !matches!(function.return_type, HirType::Unit | HirType::Error),
            }
    }
}

impl IterationProtocol {
    /// The protocol `ty`'s class speaks, or `None` when it speaks neither.
    ///
    /// When a class declares both, the iterator protocol wins: it is the one
    /// that names its own end.
    pub(super) fn of(ctx: &LowerCtx, ty: &HirType) -> Option<Self> {
        if matches!(ty, HirType::Nullable(_) | HirType::HeapWeak(_)) {
            return None;
        }
        let class = ty.peel_class_id()?;
        if ctx.program.is_trait(class) {
            return None;
        }
        let declares = |shape: &MethodShape| shape.is_declared_by(ctx, class);
        if declares(&MethodShape::HAS_NEXT) && declares(&MethodShape::NEXT) {
            Some(Self::Iterator)
        } else if declares(&MethodShape::NEXT_SLOT) && declares(&MethodShape::ELEMENT_AT) {
            Some(Self::SlotCursor)
        } else {
            None
        }
    }
}
