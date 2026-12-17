//! Whether a call argument can point into the frame of the function holding the call.
//!
//! Entry: a call and the read-only parameters of its enclosing function. Exit: one
//! [`ArgumentReach`] per argument, derived from the argument itself and from its
//! stamped read-only source after [`HirExpr::checked_read_only_source`] has judged
//! the stamp still true. The tail-call walk and the freshness sweep ask this one
//! derivation, so neither can name an argument the other refuses.

use axle_hir_core::ids::ParamId;
use axle_hir_core::verdict::ReadOnlyArgSource;

use crate::expr::HirCallExpr;

/// What an argument hands the callee, as far as the caller's frame is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgumentReach {
    /// A by-value scalar: it holds no address.
    ByValueScalar,
    /// The storage the enclosing function's own read-only parameter was handed,
    /// which belongs to its caller and outlives this frame.
    CallersStorage,
    /// Anything else: it may be an address into this frame.
    ThisFrame,
}

impl HirCallExpr {
    /// The reach of each argument, in order.
    ///
    /// `is_read_only_param` says which parameters of the enclosing function are
    /// taken behind a read-only address.
    pub fn argument_reaches<'a>(
        &'a self,
        is_read_only_param: impl Fn(ParamId) -> bool + 'a,
    ) -> impl Iterator<Item = ArgumentReach> + 'a {
        self.args.iter().enumerate().map(move |(index, argument)| {
            let stamped = self.effect.read_only_arg_source(index);
            match argument.checked_read_only_source(stamped, &is_read_only_param) {
                ReadOnlyArgSource::CallersIncomingCopy(_) => ArgumentReach::CallersStorage,
                ReadOnlyArgSource::FreshCopy => match argument.ty.is_by_value_scalar() {
                    true => ArgumentReach::ByValueScalar,
                    false => ArgumentReach::ThisFrame,
                },
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::ReadOnlyArgSource;

    use super::*;
    use crate::expr::{HirCallTarget, HirExpr, HirExprKind};

    const FORWARDED: ParamId = ParamId::new(0);
    const OTHER: ParamId = ParamId::new(1);
    const STRUCT_TYPE: TypeId = TypeId::new(1);

    fn argument(ty: HirType, param: ParamId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Param(param),
        )
    }

    fn call_stamped(args: Vec<(HirExpr, ReadOnlyArgSource)>) -> HirCallExpr {
        let (args, stamps): (Vec<_>, Vec<_>) = args.into_iter().unzip();
        let mut call = HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args,
            callee_span: Span::dummy(),
            effect: Default::default(),
        };
        call.effect.set_read_only_arg_sources(stamps);
        call
    }

    fn only_reach(call: &HirCallExpr, is_read_only: impl Fn(ParamId) -> bool) -> ArgumentReach {
        let reaches: Vec<_> = call.argument_reaches(is_read_only).collect();
        assert_eq!(reaches.len(), 1, "one argument has one reach");
        reaches[0]
    }

    fn struct_type() -> HirType {
        HirType::User(STRUCT_TYPE)
    }

    #[test]
    fn test_argument_reaches_forwarded_read_only_parameter_is_the_callers_storage() {
        let call = call_stamped(vec![(
            argument(struct_type(), FORWARDED),
            ReadOnlyArgSource::CallersIncomingCopy(FORWARDED),
        )]);
        let reach = only_reach(&call, |param| param == FORWARDED);
        assert_eq!(reach, ArgumentReach::CallersStorage);
    }

    #[test]
    fn test_argument_reaches_scalar_without_a_stamp_is_a_by_value_scalar() {
        let call = call_stamped(vec![(
            argument(HirType::I64, FORWARDED),
            ReadOnlyArgSource::FreshCopy,
        )]);
        assert_eq!(only_reach(&call, |_| false), ArgumentReach::ByValueScalar);
    }

    #[test]
    fn test_argument_reaches_struct_without_a_stamp_is_this_frame() {
        let call = call_stamped(vec![(
            argument(struct_type(), FORWARDED),
            ReadOnlyArgSource::FreshCopy,
        )]);
        assert_eq!(only_reach(&call, |_| true), ArgumentReach::ThisFrame);
    }

    /// A stamp left behind by a rewrite that put another parameter in its place
    /// does not describe the argument, so the struct is a copy in this frame.
    #[test]
    fn test_argument_reaches_stale_stamp_is_this_frame() {
        let call = call_stamped(vec![(
            argument(struct_type(), OTHER),
            ReadOnlyArgSource::CallersIncomingCopy(FORWARDED),
        )]);
        assert_eq!(only_reach(&call, |_| true), ArgumentReach::ThisFrame);
    }

    #[test]
    fn test_argument_reaches_yields_one_reach_per_argument_in_order() {
        let call = call_stamped(vec![
            (argument(HirType::I64, OTHER), ReadOnlyArgSource::FreshCopy),
            (
                argument(struct_type(), FORWARDED),
                ReadOnlyArgSource::CallersIncomingCopy(FORWARDED),
            ),
            (argument(struct_type(), OTHER), ReadOnlyArgSource::FreshCopy),
        ]);
        let reaches: Vec<_> = call.argument_reaches(|param| param == FORWARDED).collect();
        assert_eq!(
            reaches,
            [
                ArgumentReach::ByValueScalar,
                ArgumentReach::CallersStorage,
                ArgumentReach::ThisFrame,
            ]
        );
    }
}
