//! The shape predicates behind the accessor stamp, and the indexes the retarget
//! reads it through.
//!
//! The predicates (`oob_guard_shape`, `non_fault_return`, `length_return`) are
//! pure — they answer what a body looks like and mutate nothing.
//! `oob_guard_shape` and `non_fault_return` are consumed by
//! [`crate::hir_analyses::relational::interproc::accessor_stamp`], which records
//! the answer on the function; `length_return` is consumed by that stamp *and* by
//! [`crate::hir_analyses::relational::interproc::size_effect`], so both read one
//! recognition of a container's size getter.
//!
//! What remains here is the bounded-accessor index the retarget needs — built
//! from the stamped shape plus the type facts already on the node (the index
//! parameter's width, the element's scalarity), derived at the point of use
//! rather than stamped: duplicating a fact the node already carries is what
//! reopens a drift channel. [`bounded_read_stamp`] is the **single gate** that
//! decides whether a function qualifies, so the retarget here and the coalesce
//! pass that opens a `??` through the same accessor agree by construction. The
//! length-accessor index is the shared recognition in
//! [`crate::hir_analyses::relational::interproc::size_effect`], re-exported here
//! so the retarget names it `LenAccessor`.
//!
//! Every `_ =>` arm here is a shape recogniser answering "not this form"; none
//! dispatches over all expression kinds, so none can hide a new one.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::ops::{CmpOp, LogicOp};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirAccessor, HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::hir_analyses::relational::domain::decompose::self_field;
use crate::hir_analyses::relational::domain::ty_facts::int_bits;

/// The upper-bound target a recognised bounded accessor checks its index
/// against — the `(class, length field, index width, index position)` group the
/// read ([`BoundedRead`]) and the write ([`super::write::BoundedWrite`]) both
/// carry. Grouped so the same-typed `u32`s cannot be transposed at a call.
///
/// `pub(crate)` so the coalesce pass can name the shared gate's answer
/// ([`bounded_read_stamp`]) rather than re-deriving the same fields itself.
#[derive(Clone, Copy)]
pub(crate) struct BoundSpec {
    pub(crate) class: TypeId,
    /// The length field `F` the guard bounds against (`index >= self.<F>`).
    pub(crate) length_field: u32,
    /// Bit-width of the accessor's index parameter type (the `TP` in
    /// `index: TP`). The retarget substitutes `i as TP` for the index; the width
    /// gate (`index_bits >= len_bits`) proves that cast lossless, so the spliced
    /// `data[(i as TP) as i64]` reads the very slot the guard bounded.
    pub(crate) index_bits: u32,
    /// Parameter position of the index argument (call `args[index_param]`). The
    /// dataflow bridge proves its bound about the call's second argument only, so
    /// it is trusted only when this is that position.
    pub(crate) index_param: usize,
}

/// A recognised *bounded read* accessor — faults `null` on an out-of-range
/// index, else returns `self.<data>[index]`.
#[derive(Clone)]
pub(super) struct BoundedRead {
    pub(super) bound: BoundSpec,
    /// The non-fault return expression (`self.<data>[index as i64]`), spliced in
    /// at the call site with the actuals substituted.
    pub(super) happy_path: HirExpr,
    /// The element type is an ownership-free scalar (the retarget gate).
    pub(super) elem_scalar: bool,
}

/// The single gate deciding whether `f` is a bounded-read accessor the fault tier
/// may act on, returning the `(spec, happy path)` the retarget needs — or `None`.
///
/// One gate, not two. A bounded read is *acted on* twice: `fault_lower` retargets
/// it, `accessor_coalesce` opens a `??` through it. They qualify when the accessor
/// stamp says so AND the function has a real receiver and class AND its index
/// parameter has an integer width. A gate that checks fewer of these admits a
/// shape the other refuses, so the two consumers would disagree about the same
/// function — the retarget bounding an index whose width it cannot prove. The
/// scalarity of the element is left to the caller (it reads it off the returned
/// happy path), and so is whether the callee's summary guard agrees with the
/// stamp, which only the consumer that needs the guard expression can check.
pub(crate) fn bounded_read_stamp(f: &HirFunction) -> Option<(BoundSpec, &HirExpr)> {
    // A bounded accessor reads `self.<F>` — a receiver-less function (a free fn,
    // or a `static fn` whose first parameter is an ordinary argument) has no
    // `self`, and reading its `Param(0)` as one would bound the wrong value.
    f.receiver_param()?;
    let class = f.kind.class()?;
    let HirAccessor::BoundedRead {
        index_param,
        bound_field,
        happy_path,
    } = f.accessor.as_ref()?
    else {
        return None;
    };
    let index_param = *index_param as usize;
    // A non-integer index parameter (no width) is never dischargeable — reject
    // rather than risk an unproven truncation.
    let index_bits = f.params.get(index_param).and_then(|p| int_bits(&p.ty))?;
    Some((
        BoundSpec {
            class,
            length_field: *bound_field,
            index_bits,
            index_param,
        },
        happy_path,
    ))
}

/// Index the program's stamped bounded-read accessors by function — the one place
/// the [`bounded_read_stamp`] gate is applied over the whole program.
pub(super) fn bounded_reads(program: &HirProgram) -> HashMap<FunctionId, BoundedRead> {
    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        let Some((bound, happy_path)) = bounded_read_stamp(f) else {
            continue;
        };
        // The slot's `NullableWrap` is not the value: the payload is. A numeric
        // narrowing stays, since the scalarity gate must still see it.
        let happy = happy_path.peel_nullable_wrap();
        out.insert(
            f.id,
            BoundedRead {
                bound,
                elem_scalar: happy.ty.is_value_primitive(),
                happy_path: happy.clone(),
            },
        );
    }
    out
}

/// The index parameter and the self field a recognised out-of-range guard
/// compares it against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OobGuard {
    /// The parameter holding the index the guard bounds.
    pub(crate) index_param: ParamId,
    /// The self field `F` the guard bounds it against (`index >= self.<F>`).
    pub(crate) bound_field: u32,
}

impl OobGuard {
    /// The index parameter's position in the argument list, the one place its
    /// identity is read as an index.
    pub(crate) fn index_position(self) -> usize {
        self.index_param.0 as usize
    }
}

/// The guard `index < 0 || (index as i64) >= self.<F>` — the canonical
/// bounded-read fault. `index` is a parameter; `F` a self field.
pub(crate) fn oob_guard_shape(guard: &HirExpr, recv: Option<ParamId>) -> Option<OobGuard> {
    let HirExprKind::LogicBinary(b) = &guard.kind else {
        return None;
    };
    if !matches!(b.op, LogicOp::Or) {
        return None;
    }
    // `index >= self.<F>` on one side (the upper bound), `index < 0` on the other.
    let upper = upper_bound(&b.lhs, recv).or_else(|| upper_bound(&b.rhs, recv))?;
    let lower = lower_zero(&b.lhs).or_else(|| lower_zero(&b.rhs))?;
    (upper.index_param == lower).then_some(upper)
}

/// The guard half `(param [as i64]) >= self.<F>`.
fn upper_bound(e: &HirExpr, recv: Option<ParamId>) -> Option<OobGuard> {
    let HirExprKind::CmpBinary(b) = &e.kind else {
        return None;
    };
    if !matches!(b.op, CmpOp::GreaterEq) {
        return None;
    }
    let index_param = param_of(b.lhs.peel_widening_int_casts())?;
    let bound_field = self_field(&b.rhs, recv)?;
    Some(OobGuard {
        index_param,
        bound_field,
    })
}

/// The parameter for `param < 0`.
fn lower_zero(e: &HirExpr) -> Option<ParamId> {
    let HirExprKind::CmpBinary(b) = &e.kind else {
        return None;
    };
    if !matches!(b.op, CmpOp::Less) {
        return None;
    }
    let p = param_of(b.lhs.peel_widening_int_casts())?;
    matches!(&b.rhs.kind, HirExprKind::IntLiteral(0)).then_some(p)
}

// The length-accessor index is the shared recognition in the size-effect module,
// keyed by `FunctionId`; re-exported here so the retarget names it `LenAccessor`.
pub(super) use crate::hir_analyses::relational::interproc::size_effect::LengthAccessor as LenAccessor;

/// The field `F` when `body` is exactly `return self.<F> [as T]` and nothing else.
///
/// A body with any other statement is not a pure getter: the extra statement may
/// shrink the container (`if (dirty) { self.rebuild(); } return self.len;`), and a
/// length accessor is the one call that does not invalidate a guard.
///
/// Every cast around the field is peeled, narrowing ones included. A length is a
/// non-negative count: narrowing it keeps the value, shrinks it or turns it
/// negative, and a bound that is smaller or negative never admits an index the
/// full count would refuse. The consumer's width gate (`index_bits >= len_bits`)
/// is stated on the accessor's declared return type.
pub(crate) fn length_return(body: &HirBlock, recv: Option<ParamId>) -> Option<u32> {
    let ret = sole_return(body)?;
    self_field(ret.peel_casts(), recv)
}

/// The value of a body that consists of that one return and nothing more: either
/// the block result alone, or a lone `return <e>` statement.
fn sole_return(body: &HirBlock) -> Option<&HirExpr> {
    match (body.stmts.as_slice(), body.result.as_deref()) {
        ([], Some(result)) => Some(result),
        ([only], None) => match &only.kind {
            HirStmtKind::Return(Some(e)) => Some(e),
            _ => None,
        },
        _ => None,
    }
}

/// The non-fault return value of a bounded read — the single, **unconditional**
/// trailing `return <expr>` (or block result) after the leading fault-guard `if`,
/// referencing only `self` / parameters. Rejects any branchy tail (several
/// returns, or a `return` nested inside an `if` / loop) and any tail that binds a
/// local the spliced expression reads.
///
/// The strictness is soundness: the splice is unconditional, so a conditional
/// early `return` found first would be returned for every index, and a
/// tail-local in the spliced expression would dangle at the call site.
pub(crate) fn non_fault_return(body: &HirBlock) -> Option<HirExpr> {
    // Everything after the guard (`stmts[0]`) is the happy path.
    let tail = body.stmts.get(1..)?;
    let happy = tail_return(tail, body.result.as_deref())?;
    // A free `Local` in the spliced expression would dangle at the call site.
    (!mentions_local(&happy)).then_some(happy)
}

/// The single unconditional return of a straight-line tail: exactly one trailing
/// `return <e>` (optionally wrapped in one plain / `unsafe` block, which lowers to
/// a `Block`), or the block result when the tail carries no statement. `None` for
/// any branchy or multi-statement tail.
fn tail_return(tail: &[HirStmt], result: Option<&HirExpr>) -> Option<HirExpr> {
    match tail {
        [] => result.cloned(),
        [only] => match &only.kind {
            HirStmtKind::Return(Some(e)) => Some(e.clone()),
            HirStmtKind::Block(b) => tail_return(&b.stmts, b.result.as_deref()),
            _ => None,
        },
        _ => None,
    }
}

/// `true` when `e`'s subtree reads a `Local` — a binding local to the accessor
/// body, which has no meaning once the expression is spliced at a call site.
pub(super) fn mentions_local(e: &HirExpr) -> bool {
    struct LocalReader {
        found: bool,
    }
    impl HirVisit for LocalReader {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(&e.kind, HirExprKind::Local(_)) {
                self.found = true;
            }
            if !self.found {
                walk_hir_expr(self, e);
            }
        }
    }
    let mut reader = LocalReader { found: false };
    reader.visit_expr(e);
    reader.found
}

fn param_of(e: &HirExpr) -> Option<ParamId> {
    match &e.kind {
        HirExprKind::Param(p) => Some(*p),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirFieldExpr;
    use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt};

    use super::*;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }
    fn ret(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(e)), Span::dummy())
    }
    /// A stand-in for the leading fault-guard `stmts[0]`, which `non_fault_return`
    /// skips unconditionally.
    fn guard_placeholder() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(node(HirExprKind::IntLiteral(0))),
            Span::dummy(),
        )
    }

    /// A branchy tail — `if (cond) { return A } return B` — must be rejected:
    /// splicing the conditional `A` unconditionally returns the wrong element for
    /// every index. Reddens without the strict single-unconditional-tail rule.
    #[test]
    fn test_non_fault_return_rejects_a_conditional_early_return() {
        let inner = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: node(HirExprKind::BoolLiteral(true)),
                then_block: HirBlock::new(
                    vec![ret(node(HirExprKind::IntLiteral(1)))],
                    Span::dummy(),
                ),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(
            vec![
                guard_placeholder(),
                inner,
                ret(node(HirExprKind::IntLiteral(2))),
            ],
            Span::dummy(),
        );
        assert!(
            non_fault_return(&body).is_none(),
            "a bounded read with a conditional early return is not a single \
             unconditional trailing return — it must not be recognised"
        );
    }

    /// A single trailing return that reads a **local** bound in the accessor body
    /// must be rejected: splicing it at a call site would reference a binding that
    /// does not exist there (a dangling local).
    #[test]
    fn test_non_fault_return_rejects_a_tail_local() {
        let body = HirBlock::new(
            vec![
                guard_placeholder(),
                ret(node(HirExprKind::Local(LocalId::new(5)))),
            ],
            Span::dummy(),
        );
        assert!(
            non_fault_return(&body).is_none(),
            "a happy path reading a tail-local would dangle when spliced"
        );
    }

    fn self_len() -> HirExpr {
        node(HirExprKind::Field(HirFieldExpr::new(
            Box::new(node(HirExprKind::SelfExpr)),
            2,
            TypeId::new(1),
        )))
    }

    /// `if (dirty) { self.rebuild(); } return self.len;` is not a length getter:
    /// the extra statement may shrink the container, and a recognised getter is
    /// the one call that keeps every guard alive. Reddens when the first
    /// top-level `return` is accepted regardless of what precedes it.
    #[test]
    fn test_length_return_rejects_a_body_with_a_statement_before_the_return() {
        let body = HirBlock::new(vec![guard_placeholder(), ret(self_len())], Span::dummy());
        assert!(length_return(&body, Some(ParamId::new(0))).is_none());
    }

    /// The pure getter, as a lone `return` or as the block result, is recognised.
    #[test]
    fn test_length_return_accepts_a_lone_return_and_a_block_result() {
        let lone = HirBlock::new(vec![ret(self_len())], Span::dummy());
        assert_eq!(length_return(&lone, Some(ParamId::new(0))), Some(2));
        let mut result_only = HirBlock::new(vec![], Span::dummy());
        result_only.result = Some(Box::new(self_len()));
        assert_eq!(length_return(&result_only, Some(ParamId::new(0))), Some(2));
    }

    /// The straight-line accessor shape — a single unconditional `return <expr>`
    /// referencing only a parameter (no local) — IS recognised (the happy sample
    /// stays green; the strict rule rejects only branchy / local-reading tails).
    #[test]
    fn test_non_fault_return_accepts_a_single_param_return() {
        let happy = node(HirExprKind::Param(ParamId::new(1)));
        let body = HirBlock::new(vec![guard_placeholder(), ret(happy)], Span::dummy());
        assert!(
            non_fault_return(&body).is_some(),
            "a single unconditional return referencing no local is the recognised happy path"
        );
    }
}
