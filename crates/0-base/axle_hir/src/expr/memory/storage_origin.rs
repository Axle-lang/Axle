//! The one exhaustive reading of what an expression is, as a source of storage.
//!
//! Every question of the form "does this expression make storage the receiver
//! solely owns" starts from [`HirExpr::storage_origin`]: one `match` over every
//! `HirExprKind`, no wildcard, so a new variant breaks here and nowhere else.
//! The questions differ in how far they look through wrappers, whether they
//! count a stack object, and what they ask of a struct's fields; each is a named
//! projection on `HirExpr` or a `match` over the origin, never a second walk of
//! the expression kinds.

use axle_hir_core::ids::{LocalId, ParamId};

use crate::expr::{
    HirAllocation, HirAwait, HirAwaitTimeout, HirCallExpr, HirExpr, HirExprKind, HirStructInit,
};
use crate::stmt::HirBlock;

/// Where the storage an expression evaluates to comes from: no wrapper is peeled
/// and no callee or tier is consulted. An `await` of a call is that call, since
/// waiting changes when the value arrives and not who made it.
#[derive(Clone, Copy, Debug)]
pub enum StorageOrigin<'e> {
    /// `new T(..)`: one heap object, with its construction facts.
    Object(&'e HirAllocation),
    /// A stack or arena object: the frame reclaims it, no release frees it.
    FrameObject,
    /// `share new`: a counted object, released through its count.
    SharedObject,
    /// A count raised on an owned value: released through that count.
    ShareOfOwned,
    /// A lambda or closure: released through its environment's teardown.
    Environment,
    /// `new T[n]`: a zeroed buffer whose slots read null until written.
    ZeroedBuffer,
    /// An array literal: a buffer filled at construction by these elements.
    ArrayLiteral(&'e [HirExpr]),
    /// `T[n](value)`: one value written into every slot.
    ArrayRepeat,
    /// A buffer copied from other arrays.
    ArrayConcat,
    /// A `string` copied from other strings.
    StringConcat,
    /// The result of a call, awaited or not: fresh only when the callee hands it
    /// over.
    Call(&'e HirCallExpr),
    /// The result of a wait that names no call: a handle read from somewhere, a
    /// join, or a wait with a deadline.
    Awaited,
    /// A launch whose value arrives later: a spawn, or a coroutine.
    Launch,
    /// `Thread::run` or `Thread::create`: a new `Thread`, which its owner lets go of.
    ThreadHandle,
    /// A struct literal: a value with no header of its own.
    StructLiteral(&'e HirStructInit),
    /// An enum constructor: an inline value.
    EnumLiteral(&'e [HirExpr]),
    /// A tuple literal: an inline value.
    TupleLiteral,
    /// A block in value position; its tail is the value.
    Block(&'e HirBlock),
    /// A `?:`, a `match`, a `match type` or a `??`: one of several values.
    Branch,
    /// A cast: the same storage under another type.
    Cast,
    /// The `null` literal.
    Null,
    /// A string literal: static storage nobody releases.
    StringLiteral,
    /// A read of a local.
    LocalRead(LocalId),
    /// A read of a parameter.
    ParamRead(ParamId),
    /// A read out of a container, which releases what it holds: a field, a slot.
    Projection,
    /// An object taken back out of its `Shared<T>`: the taker is its one owner.
    Unshared,
    /// A `Weak<T>` made from a `Shared<T>`: released through the weak count.
    WeakShare,
    /// Any other read of storage that already existed: a global, `self`, what a
    /// store left in its place.
    OtherRead,
    /// A scalar, a query or an effect: no storage.
    NoStorage,
}

impl StorageOrigin<'_> {
    /// Whether a value of this origin, laid out in its own slot, is made where it is written:
    /// a literal, or what a call hands back. Any other one is read from a name or a place
    /// that holds it.
    pub fn is_a_new_value(self) -> bool {
        matches!(
            self,
            Self::Call(_)
                | Self::StructLiteral(_)
                | Self::EnumLiteral(_)
                | Self::TupleLiteral
                | Self::ArrayLiteral(_)
        )
    }
}

impl HirExpr {
    /// Whether the value is made where it is written, in every arm of a choice
    /// ([`StorageOrigin::is_a_new_value`]). An array literal is new whatever its elements are.
    pub fn is_made_where_it_is_written(&self) -> bool {
        let value = self.peel_casts();
        if value.storage_origin().is_a_new_value() {
            return true;
        }
        let arms = value.value_children().unwrap_or_default();
        !arms.is_empty() && arms.into_iter().all(Self::is_made_where_it_is_written)
    }

    /// Where the storage `self` evaluates to comes from. The node is read bare:
    /// a reader that looks through casts or blocks peels first.
    pub fn storage_origin(&self) -> StorageOrigin<'_> {
        match &self.kind {
            HirExprKind::HeapAlloc(alloc) => StorageOrigin::Object(alloc),
            HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_) => StorageOrigin::FrameObject,
            HirExprKind::SharedAlloc(_) => StorageOrigin::SharedObject,
            HirExprKind::ShareOwned(_) => StorageOrigin::ShareOfOwned,
            HirExprKind::Closure(_) => StorageOrigin::Environment,
            HirExprKind::NewArray(_) => StorageOrigin::ZeroedBuffer,
            HirExprKind::ArrayInit(elements) => StorageOrigin::ArrayLiteral(elements),
            HirExprKind::HeapArrayInit { elements, .. } => StorageOrigin::ArrayLiteral(elements),
            HirExprKind::ArrayRepeat { .. } => StorageOrigin::ArrayRepeat,
            HirExprKind::ArrayConcat { .. } => StorageOrigin::ArrayConcat,
            HirExprKind::StringConcat { .. } => StorageOrigin::StringConcat,
            HirExprKind::Call(call) => StorageOrigin::Call(call),
            HirExprKind::Await(HirAwait { future, .. })
            | HirExprKind::AwaitTimeout(HirAwaitTimeout { future, .. }) => {
                match future.call_behind_the_future() {
                    Some(call) => StorageOrigin::Call(call),
                    None => StorageOrigin::Awaited,
                }
            }
            HirExprKind::Spawn(spawn) => match spawn.runtime.is_pooled() {
                true => StorageOrigin::Launch,
                false => StorageOrigin::ThreadHandle,
            },
            HirExprKind::CoroCreate(_) | HirExprKind::JoinCreate(_) => StorageOrigin::Launch,
            HirExprKind::StructInit(literal) => StorageOrigin::StructLiteral(literal),
            HirExprKind::EnumCtor { payload, .. } => StorageOrigin::EnumLiteral(payload),
            HirExprKind::TupleInit(_) => StorageOrigin::TupleLiteral,
            HirExprKind::Block(block) => StorageOrigin::Block(block),
            HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_) => StorageOrigin::Branch,
            HirExprKind::Cast(_) => StorageOrigin::Cast,
            HirExprKind::NullLiteral => StorageOrigin::Null,
            HirExprKind::StringLiteral(_) => StorageOrigin::StringLiteral,
            HirExprKind::Local(local) => StorageOrigin::LocalRead(*local),
            HirExprKind::Param(param) => StorageOrigin::ParamRead(*param),
            HirExprKind::Field(_) | HirExprKind::SafeField(_) | HirExprKind::Index(_) => {
                StorageOrigin::Projection
            }
            HirExprKind::TryUnwrapShared(_) => StorageOrigin::Unshared,
            HirExprKind::Downgrade(_) => StorageOrigin::WeakShare,
            HirExprKind::Global(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::RefcountInc { .. } => StorageOrigin::OtherRead,
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::Unary(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => StorageOrigin::NoStorage,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AllocationShape, HirAllocStrategy, SpawnRuntime};

    use super::StorageOrigin;
    use crate::expr::HirAllocation;
    use crate::expr::{
        HirAwait, HirCallExpr, HirCallTarget, HirConditional, HirExpr, HirExprKind, HirSpawn,
    };

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn allocation() -> HirAllocation {
        HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(1),
            args: Vec::new(),
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }
    }

    const CALLEE: FunctionId = FunctionId::new(7);

    fn call() -> HirExpr {
        expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(CALLEE),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: Default::default(),
        }))
    }

    fn spawned(launched: HirExpr) -> HirExpr {
        expr(HirExprKind::Spawn(HirSpawn::launch(
            Box::new(launched),
            SpawnRuntime::Task,
        )))
    }

    fn awaited(future: HirExpr) -> HirExpr {
        expr(HirExprKind::Await(HirAwait {
            future: Box::new(future),
            unwind: Default::default(),
        }))
    }

    fn is_the_result_of_the_callee(value: &HirExpr) -> bool {
        matches!(
            value.storage_origin(),
            StorageOrigin::Call(call)
                if matches!(call.target, HirCallTarget::Function(CALLEE))
        )
    }

    #[test]
    fn test_storage_origin_awaited_call_is_the_call() {
        for value in [call(), awaited(call()), awaited(spawned(call()))] {
            assert!(is_the_result_of_the_callee(&value), "{value:?}");
        }
    }

    #[test]
    fn test_storage_origin_wait_without_a_call_names_none() {
        let handle = awaited(expr(HirExprKind::Local(LocalId::new(1))));
        let built = awaited(spawned(expr(HirExprKind::HeapAlloc(allocation()))));
        for value in [handle, built] {
            assert!(
                matches!(value.storage_origin(), StorageOrigin::Awaited),
                "{value:?}"
            );
        }
    }

    #[test]
    fn test_storage_origin_launch_is_not_its_result() {
        assert!(matches!(
            spawned(call()).storage_origin(),
            StorageOrigin::Launch
        ));
    }

    #[test]
    fn test_storage_origin_heap_alloc_is_an_object_shaped_allocation() {
        let node = expr(HirExprKind::HeapAlloc(allocation()));
        assert!(matches!(node.storage_origin(), StorageOrigin::Object(_)));
        assert_eq!(node.allocation_shape(), Some(AllocationShape::Object));
    }

    #[test]
    fn test_storage_origin_stack_object_is_frame_owned_not_a_shape() {
        let stack = expr(HirExprKind::StackAlloc(allocation()));
        assert!(matches!(stack.storage_origin(), StorageOrigin::FrameObject));
        assert_eq!(stack.allocation_shape(), None);
    }

    #[test]
    fn test_storage_origin_array_literal_carries_its_elements() {
        let literal = expr(HirExprKind::ArrayInit(vec![expr(HirExprKind::IntLiteral(
            1,
        ))]));
        let StorageOrigin::ArrayLiteral(elements) = literal.storage_origin() else {
            panic!("an array literal must read as one");
        };
        assert_eq!(elements.len(), 1);
        assert_eq!(
            literal.allocation_shape(),
            Some(AllocationShape::ArrayBuffer)
        );
    }

    /// An array literal is made here though it holds a name; a choice is when each arm is.
    #[test]
    fn test_is_made_where_it_is_written_asks_the_literal_and_every_arm() {
        let name = || expr(HirExprKind::Local(LocalId::new(1)));
        let array = || expr(HirExprKind::ArrayInit(vec![name()]));
        let between = |then_expr: HirExpr, else_expr: HirExpr| {
            expr(HirExprKind::Ternary(HirConditional {
                cond: Box::new(expr(HirExprKind::BoolLiteral(true))),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }))
        };

        assert!(array().is_made_where_it_is_written());
        assert!(call().is_made_where_it_is_written());
        assert!(between(array(), call()).is_made_where_it_is_written());
        assert!(!between(array(), name()).is_made_where_it_is_written());
        assert!(!name().is_made_where_it_is_written());
    }

    #[test]
    fn test_storage_origin_reads_and_scalars_allocate_nothing() {
        let read = expr(HirExprKind::Local(LocalId::new(3)));
        assert!(matches!(
            read.storage_origin(),
            StorageOrigin::LocalRead(local) if local == LocalId::new(3)
        ));
        assert_eq!(read.allocation_shape(), None);
        let scalar = expr(HirExprKind::IntLiteral(1));
        assert!(matches!(scalar.storage_origin(), StorageOrigin::NoStorage));
        assert_eq!(scalar.allocation_shape(), None);
    }

    #[test]
    fn test_storage_origin_null_is_not_an_allocation() {
        let null = expr(HirExprKind::NullLiteral);
        assert!(matches!(null.storage_origin(), StorageOrigin::Null));
        assert_eq!(null.allocation_shape(), None);
    }
}

#[cfg(test)]
#[path = "storage_origin_tests.rs"]
mod storage_origin_tests;
