//! One worker thunk per distinct launch shape, however many sites launch it.
//!
//! A thunk is a function of what it enters, what it does with the value, the
//! layout of the argument block, and what it does with each argument once the
//! target returns — and of nothing else about the site. Two sites agreeing on
//! all four would emit the same body twice; the second reuses the first.
//!
//! Each component is a different answer, and two sites differing in any one
//! of them need two thunks: a site that hands its argument to the task and one
//! that lends it emit different releases after the call, and sharing a body
//! would release a lent value or leak a handed one.
//!
//! The table is a list, searched linearly: the key holds types that are only
//! comparable, and a module holds as many entries as it has distinct launch
//! shapes.

use axle_hir::{ArgHandover, AsyncDropKind, FunctionId, HandedRelease, HirType, TypeId};

use axle_codegen_kernel::ir::Function;
use axle_codegen_kernel::types::Repr;

/// What a thunk enters.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ThunkTarget<'ctx> {
    /// A direct call of this function — a free function or a method.
    Call(Function<'ctx>),
    /// `new Class(args)` through this constructor.
    Construct(Function<'ctx>, TypeId),
    /// The coroutine this resume function drives, over a frame of this type.
    Drive(FunctionId, TypeId),
}

/// What a thunk does with its target's value.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ResultFate {
    /// Widened into the slot as this type.
    Handed(HirType),
    /// Released in place, or left alone.
    Discarded {
        /// The runtime-named release, when the value has one.
        release: Option<AsyncDropKind>,
        /// The element walk or destructor the value needs instead.
        walked: Option<WalkedRelease>,
    },
}

/// A discarded result's release that no [`AsyncDropKind`] names, with the type
/// that sizes it: a `T[]`'s free reads its element type, and the thunk's key
/// must tell two arrays of different elements apart.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct WalkedRelease {
    pub(super) release: HandedRelease,
    /// The result's type.
    pub(super) ty: HirType,
}

/// Everything a thunk body is a function of.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ThunkKey<'ctx> {
    pub(super) target: ThunkTarget<'ctx>,
    pub(super) result: ResultFate,
    /// The argument block's field types, in order.
    pub(super) arg_reprs: Vec<Repr<'ctx>>,
    /// Each argument's type — a transferred array's release reads its element
    /// type to size the free, which the block's field type does not say.
    pub(super) arg_tys: Vec<HirType>,
    /// Each argument's handover, in order.
    pub(super) handover: Vec<ArgHandover>,
}

/// The thunks a module has built, keyed by what they are a function of.
#[derive(Default)]
pub(crate) struct SpawnThunks<'ctx> {
    built: Vec<(ThunkKey<'ctx>, Function<'ctx>)>,
}

impl<'ctx> SpawnThunks<'ctx> {
    /// The thunk already built for `key`, if any.
    pub(super) fn find(&self, key: &ThunkKey<'ctx>) -> Option<Function<'ctx>> {
        self.built
            .iter()
            .find(|(built, _)| built == key)
            .map(|(_, thunk)| *thunk)
    }

    /// Remember `thunk` as the body for `key`.
    pub(super) fn record(&mut self, key: ThunkKey<'ctx>, thunk: Function<'ctx>) {
        self.built.push((key, thunk));
    }
}
