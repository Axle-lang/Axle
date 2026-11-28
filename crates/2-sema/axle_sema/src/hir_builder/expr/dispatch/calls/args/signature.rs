//! Arity + arg-type checks for resolved call targets, plus the
//! implicit-widening cast wrapper for numeric arg/param mismatches.

use std::mem;

use axle_diagnostics::Span;
use axle_hir::build::NodeBuilder;
use axle_hir::{
    builtins, CastKind, FunctionId, HirCastExpr, HirExpr, HirExprKind, HirType, NodeIdAllocator,
    ParamId, ScalarSignedness,
};

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::coerce::classify_cast;
use crate::hir_builder::expr::coerce::slot_fit;
use crate::hir_builder::expr::coerce::struct_value;
use crate::hir_builder::expr::coerce::window_store;
use crate::hir_builder::expr::literals;
use crate::hir_builder::expr::mem::value_gestures;
use crate::hir_builder::stdlib_class;

/// Check a builtin call against the arity its own table entry declares.
///
/// [`axle_hir::builtins::arity_for`] and not the builtin's *name*: `BUILTINS`
/// is where a builtin's shape is stated, and its header says every lookup —
/// name, id, return type, arity — derives from that one table so the pieces
/// cannot drift apart.
///
/// Reading the arity from the table covers every entry, including one added
/// after this was written; a match on named builtins covers the ones it names
/// and nothing else, without saying so.
pub(crate) fn check_builtin_signature(
    ctx: &mut LowerCtx,
    id: axle_hir::BuiltinId,
    args: &[HirExpr],
    span: Span,
) {
    use axle_hir::builtins::Arity;
    // An id past the table is not this check's business — resolution never
    // produced one, and inventing a diagnostic for it would report the
    // compiler's own bug as the user's.
    let Some(arity) = builtins::arity_for(id) else {
        return;
    };
    let got = args.len();
    let shortfall = match arity {
        Arity::Exact(n) if got != n as usize => Some(n as usize),
        Arity::AtLeast(n) if got < n as usize => Some(n as usize),
        Arity::Exact(_) | Arity::AtLeast(_) | Arity::Variadic => None,
    };
    if let Some(expected) = shortfall {
        ctx.err(SemanticError::wrong_argument_count(expected, got, span));
    }
}

/// Validate a resolved top-level function call against the callee's
/// declared signature. Emits `E0006` for arity mismatches and `E0001`
/// for each argument whose type doesn't match its parameter slot.
/// The callee must already be lowered (`ctx.program.functions[fid]`
/// available). No-op for forward references.
pub(crate) fn check_call_signature(
    ctx: &mut LowerCtx,
    fid: FunctionId,
    args: &mut [HirExpr],
    call_span: Span,
) {
    check_call_signature_subst(ctx, fid, args, call_span, &[])
}

/// Like [`check_call_signature`] but applies a `TypeParam(i) →
/// subst[i]` substitution to every declared param type before the
/// assignability check. Used by method calls on generic class
/// instantiations — the receiver's `type_args` drive the
/// substitution so `ArrayList<i32>.add("foo")` is rejected as
/// `argument_type_mismatch: expected i32, got string` rather than
/// the meaningless `expected T0, got string`.
///
/// Passing an empty `subst` is equivalent to
/// [`check_call_signature`] — the function is the substitution-
/// aware base and the non-substituting form is a thin wrapper.
pub(crate) fn check_call_signature_subst(
    ctx: &mut LowerCtx,
    fid: FunctionId,
    args: &mut [HirExpr],
    call_span: Span,
    subst: &[HirType],
) {
    let Some(func) = ctx.program.functions.get(fid.0 as usize) else {
        return;
    };
    let receiver = LeadingReceiver::of(func.receiver_param());
    let expected = func.params.len();
    let found = args.len();
    if expected != found {
        ctx.err(SemanticError::wrong_argument_count(
            expected, found, call_span,
        ));
        return;
    }
    // Clone the param types so we can release the immutable borrow on
    // `ctx.program` before emitting diagnostics via `ctx.err`.
    let raw_params: Vec<HirType> = func.params.iter().map(|p| p.ty.clone()).collect();
    let params: Vec<HirType> = if subst.is_empty() {
        raw_params
    } else {
        raw_params
            .iter()
            .map(|p| stdlib_class::substitute(p, subst))
            .collect()
    };
    coerce_call_args(ctx, &params, args, receiver);
    value_gestures::check_arguments(ctx, fid, args);
}

/// Whether a call's first argument is its receiver.
///
/// A receiver is passed as the address of its storage whatever its parameter
/// is declared as — a signature read before its method is lowered still types
/// `self` as the value — so it is never read through as a struct argument is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeadingReceiver {
    /// `args[0]` is the receiver.
    Present,
    /// Every argument is an ordinary one.
    Absent,
}

impl LeadingReceiver {
    /// The verdict for a callee whose receiver parameter is `receiver`.
    fn of(receiver: Option<ParamId>) -> Self {
        match receiver {
            Some(_) => Self::Present,
            None => Self::Absent,
        }
    }

    /// How many leading arguments are the receiver's.
    fn slots(self) -> usize {
        match self {
            Self::Present => 1,
            Self::Absent => 0,
        }
    }
}

/// Coerce each call argument into its parameter slot, in order: primitive→
/// trait boxing, then assignability (emitting `E0001` on mismatch), then
/// implicit numeric widening and nullable materialisation. This is the
/// single per-argument boundary shared by the resolved-call path
/// ([`check_call_signature_subst`]), the indirect / function-value path
/// ([`check_indirect_signature`]), the `new` path and the trait-dispatched
/// call, so all apply the coercions uniformly and none can drift out of the
/// box-coercion step (a missed `try_box_coercion` diverges a primitive into a
/// `Trait` slot).
///
/// The box wrap replaces the argument and stands in for the assignability
/// check, so the numeric / nullable wraps are skipped for a boxed arg.
///
/// The numeric wrap matters because, without an HIR cast node, codegen passes
/// the source-width LLVM value into the target-width slot — on x86_64 the high
/// bits are then left zero-filled, so `getOrDefault("dan", -1)` would surface
/// as `4294967295` instead of `-1`.
///
/// The nullable wrap materialises the tagged `{ i1, T }` representation a value
/// flowing into a `T | null` slot needs; without it a value-primitive nullable
/// parameter receives a bare scalar (a silent miscompile).
pub(crate) fn coerce_call_args(
    ctx: &mut LowerCtx,
    params: &[HirType],
    args: &mut [HirExpr],
    receiver: LeadingReceiver,
) {
    // Every call with a signature passes through here, whether or not its callee
    // is one the caller can be held to.
    ctx.value_gestures.grants.reach_arguments(args);
    for (slot, (arg, pty)) in args.iter_mut().zip(params.iter()).enumerate() {
        // Tried before assignability: a box and a thin-function adoption make
        // the types agree, and a refusal has already named its reason, which the
        // ordinary rule would bury under "expected `extern \"C\"` fn, found fn".
        if slot_fit::fit_to_declared_slot(ctx, arg, pty).settles_assignability() {
            continue;
        }
        if !ctx.is_assignable_in(&arg.ty, pty, AssignContext::CallArgument) {
            // A bare literal takes the parameter's type (`xs.add(1)` on an
            // `ArrayList<u32>` passes a `u32`), but only once the flow has
            // failed: adopting first would retype literals that flow fine and
            // change the HIR later passes are built against. An adopted literal
            // is then an argument like any other and takes the wraps below: one
            // adopted into a `T | null` parameter is still a bare `T`.
            let adopted = (literals::adopt_literal_type(arg, pty) || arg.adopt_float_width(pty))
                && ctx.is_assignable_in(&arg.ty, pty, AssignContext::CallArgument);
            if !adopted {
                ctx.err_argument_mismatch(&arg.ty, pty, arg.span);
                continue;
            }
        }
        if slot >= receiver.slots() {
            struct_value::read_through_address(ctx, arg, pty);
        }
        // A bounded parameter is laid out as its base integer; the window is what
        // `hold_to_window` holds the argument to, last.
        wrap_implicit_widening(ctx.node_ids(), arg, pty.peel_bounds());
        wrap_nullable_param(ctx.node_ids(), arg, pty);
        hold_to_window(ctx, arg, pty);
    }
}

/// `arg` as stored into the parameter slot `pty`: unchanged unless the slot
/// declares a window, then through the same store as a `let` or a `return`
/// (`window_store`), so a call is held to a parameter's window like any other
/// boundary with a declared type.
pub(crate) fn hold_to_window(ctx: &mut LowerCtx, arg: &mut HirExpr, pty: &HirType) {
    if pty.declared_window().is_none() {
        return;
    }
    let placeholder = HirExpr::error(arg.id, arg.span, arg.ty.clone());
    let value = mem::replace(arg, placeholder);
    *arg = window_store::check_into_window(ctx, value, pty);
}

/// Validate the arguments of an indirect call against the callee value's
/// `FunctionSig`. Mirrors [`check_call_signature_subst`]'s per-argument pass
/// (arity → assignability → implicit-widening / nullable wraps) but keys off
/// the stamped signature rather than a callee [`FunctionId`]. A mismatched
/// count is a straight E0006.
pub(crate) fn check_indirect_signature(
    ctx: &mut LowerCtx,
    sig: &axle_hir::FunctionSig,
    args: &mut [HirExpr],
    call_span: Span,
) {
    if sig.params.len() != args.len() {
        ctx.err(SemanticError::wrong_argument_count(
            sig.params.len(),
            args.len(),
            call_span,
        ));
        return;
    }
    coerce_call_args(ctx, &sig.params, args, LeadingReceiver::Absent);
}

/// Wrap an argument that widens into a `T | null` parameter in a
/// [`CastKind::NullableWrap`] cast. Mirrors [`wrap_implicit_widening`]
/// for the nullable boundary: the inner expression keeps its own type
/// (so a literal still lowers at its natural width) and codegen
/// materialises the nullable representation.
///
/// A no-op when the parameter is not nullable or the argument already carries
/// the parameter's nullable type (codegen reads that as an identity).
///
/// Sema's assignability has already confirmed the payload matches the inner
/// type exactly, so the wrap never hides a width mismatch.
pub(crate) fn wrap_nullable_param(ids: &mut NodeIdAllocator, arg: &mut HirExpr, pty: &HirType) {
    if !matches!(pty, HirType::Nullable(_)) || arg.ty == *pty {
        return;
    }
    let placeholder = HirExpr::error(arg.id, arg.span, arg.ty.clone());
    let inner = mem::replace(arg, placeholder);
    // The operand keeps its own id and becomes this node's child, so the
    // wrapper takes a fresh one: two live nodes sharing one identity would
    // serve each other's facts to every id-keyed table and per-node cache.
    let (id, span) = (ids.fresh(), inner.span);
    *arg = HirExpr {
        id,
        span,
        ty: pty.clone(),
        kind: HirExprKind::Cast(HirCastExpr {
            signedness: ScalarSignedness::default(),
            expr: Box::new(inner),
            to: pty.clone(),
            kind: CastKind::NullableWrap,
            narrowing_fit: Default::default(),
        }),
    };
}

/// If `arg.ty` and `pty` are different numeric types, replace `arg` in place
/// with a `Cast` HIR node carrying the [`CastKind`] for the pair. No-op for
/// matching types and for non-numeric mismatches — either irrelevant (pointer,
/// class, …) or a pair the assignability check above already rejected.
///
/// The kind is **not** decided here: `coerce::cast_classify` owns "which kind
/// does this pair name", derives the integer direction from the two widths
/// rather than from a table of pairs, and is asked at the explicit-`as` site
/// too, so the two sites cannot disagree on a pair.
///
/// Public to the sema crate so the ctor (`expr::mem::ctor_check`),
/// `super(args)` (`stmt::super_call::super_call`), and return-expression
/// widening pass (`hir_passes::return_widening`) can share the same
/// rewriter — without it, codegen would need redundant width
/// backstops at each of those boundaries.
pub(crate) fn wrap_implicit_widening(ids: &mut NodeIdAllocator, arg: &mut HirExpr, pty: &HirType) {
    if arg.ty == *pty {
        return;
    }
    if !(arg.ty.is_numeric() && pty.is_numeric()) {
        return;
    }
    let Some(kind) = classify_cast(&arg.ty, pty) else {
        return;
    };
    // Replace `*arg` with a Cast wrapping the original. Pass through
    // a transient `Error` placeholder via `std::mem::replace` so the
    // inner HirExpr moves into the boxed `expr` slot without cloning.
    let placeholder = HirExpr::error(arg.id, arg.span, arg.ty.clone());
    let inner = mem::replace(arg, placeholder);
    let span = inner.span;
    // Fresh id for the wrapper, for the reason spelled out in
    // `wrap_nullable_param`: the operand survives as this node's child.
    let id = ids.fresh();
    *arg = HirExpr {
        id,
        span,
        ty: pty.clone(),
        kind: HirExprKind::Cast(HirCastExpr {
            signedness: ScalarSignedness::default(),
            expr: Box::new(inner),
            to: pty.clone(),
            kind,
            narrowing_fit: Default::default(),
        }),
    };
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_hir::builtins::{id_for, Arity};
    use axle_hir::{BuiltinId, HirNodeId};

    use super::*;

    /// Every builtin's arity is checked, not two named ones.
    ///
    /// No builtin with a fixed arity is reachable from user source — the
    /// `__`-prefixed ones are private and the two the prelude exposes
    /// are variadic — so no sample can exercise this. It is asserted here
    /// instead, at the level the check works, against a table entry chosen by
    /// its declared [`Arity`] rather than by its name.
    #[test]
    fn test_check_builtin_signature_rejects_a_wrong_count_on_a_fixed_arity_builtin() {
        let (id, want) = fixed_arity_builtin();
        let mut ctx = LowerCtx::new();
        check_builtin_signature(&mut ctx, id, &args(want + 1), Span::new(0, 1));
        assert_eq!(
            ctx.errors.len(),
            1,
            "a call with one argument too many must be reported"
        );
    }

    /// And accepts the declared count — the half that would still pass if the
    /// check rejected everything.
    #[test]
    fn test_check_builtin_signature_accepts_the_declared_count() {
        let (id, want) = fixed_arity_builtin();
        let mut ctx = LowerCtx::new();
        check_builtin_signature(&mut ctx, id, &args(want), Span::new(0, 1));
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
    }

    /// A variadic builtin takes any count, including none.
    #[test]
    fn test_check_builtin_signature_accepts_any_count_on_a_variadic_builtin() {
        let id = id_for(fn_name::PRINTLN).expect("`println` is a builtin");
        assert!(matches!(builtins::arity_for(id), Some(Arity::Variadic)));
        let mut ctx = LowerCtx::new();
        check_builtin_signature(&mut ctx, id, &args(3), Span::new(0, 1));
        check_builtin_signature(&mut ctx, id, &args(0), Span::new(0, 1));
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
    }

    /// A builtin the table declares `Exact(n)`, with that `n`. Found by its
    /// declared arity so the test does not name a builtin either.
    fn fixed_arity_builtin() -> (axle_hir::BuiltinId, usize) {
        for i in 0.. {
            let id = BuiltinId::new(i);
            match builtins::arity_for(id) {
                Some(Arity::Exact(n)) => return (id, n as usize),
                Some(_) => continue,
                None => break,
            }
        }
        panic!("the builtin table declares no `Arity::Exact` entry");
    }

    fn args(n: usize) -> Vec<HirExpr> {
        (0..n)
            .map(|_| {
                HirExpr::new(
                    HirNodeId::new(0),
                    Span::new(0, 1),
                    HirType::I64,
                    HirExprKind::IntLiteral(0),
                )
            })
            .collect()
    }
}
