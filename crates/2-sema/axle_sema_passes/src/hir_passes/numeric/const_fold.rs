//! HIR constant-folding pass.
//!
//! Walks every [`HirExpr`] after lowering and replaces pure literal arithmetic
//! trees with their evaluated `IntLiteral`. The work is delegated to
//! [`int_eval::try_eval`] so the same overflow / div-by-zero rules that drive
//! the let-binding overflow check also gate which expressions are folded —
//! anything `try_eval` refuses to evaluate stays in the HIR untouched.
//!
//! # Where the fold is worth having
//!
//! Not at the floor: the pass is
//! [`PassTier::Optimise`](axle_sema_kernel::pass::PassTier::Optimise), so `-O0`
//! drops it — and from `-O1` up LLVM's own instcombine erases `add i32 2, 3`
//! whether this ran or not.
//!
//! What the optimiser cannot do is hand a literal to the rest of **sema**,
//! which is the whole purchase. `hir_analyses::alloc_routing` picks an
//! allocation's tier from a constant count or fill and runs long before any IR
//! exists, and `--emit=hir` is where a reader checks a stamp against the
//! program it was computed from.
//!
//! That first reader is also why [`fold_program`] takes an
//! [`AllocationOperands`]: the [`AllocationOperands::Keep`] run comes after the
//! drop plan is drawn, and it must not move a buffer out from under one.

use std::collections::{HashMap, HashSet};

use axle_common::Mutability;
use axle_hir_core::ids::{GlobalId, LocalId};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirConstValue, HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_function_mut, HirVisitMut};

use axle_sema_kernel::pass::Changed;

use crate::int_eval;

/// How far the local substitution reaches: to no local at all, or to any
/// binding the body provably never writes.
///
/// A named pair rather than a `bool`, because both call sites pass it
/// positionally and `fold_program(p, false)` says nothing about which half of
/// the language it is answering for (CONV-015).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum LetPropagation {
    /// Substitute an unwritten `let` for its literal, and an integer global
    /// for the constant sema stamped on it.
    ///
    /// The codegen path: the two spellings mean the same constant, so they
    /// should compile to the same facts — `for (i of 0..N)` is the loop `0..64`
    /// is to the vectoriser and the bounds hoist.
    Substitute,
    /// Leave every local identifier standing and fold only the arithmetic
    /// around it.
    ///
    /// The editor path: a binding replaced by its literal is a name the span
    /// index no longer holds, so hover and go-to-definition on it resolve to
    /// nothing — the same trade the `dce` / `peephole` / `licm` toggles make
    /// for the LSP.
    ///
    /// The default, so a caller that has not thought about it rewrites less
    /// rather than more.
    #[default]
    ConstOnly,
}

impl LetPropagation {
    /// Whether a provably-unwritten `let` may stand in for its literal.
    fn substitutes(self) -> bool {
        matches!(self, LetPropagation::Substitute)
    }
}

/// Whether the fold may rewrite an allocation's tier-deciding operands — the
/// one thing the two pass rows that call [`fold_program`] differ by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_passes) enum AllocationOperands {
    /// Freeze an allocation's count and fill to literals when they fold. This
    /// is the run before the drop plan is drawn, and its verdict reports the
    /// freeze.
    Fold,
    /// Leave every allocation's tier-deciding operand alone. This is the run
    /// after the drop plan is drawn: freezing a count is the one rewrite here
    /// that moves storage. `alloc_routing` reads the new literal and may pick
    /// `StackAlloca`, while `drop_insertion` has already written a `FreeArray`
    /// for a heap buffer, which would then free a frame address.
    ///
    /// Refusing that one rewrite is also what makes the row's tier true:
    /// `PassTier::Optimise` means the pass can be left out with no observable
    /// difference (CONV-037), which a pass that relocates a buffer cannot claim.
    /// The cost is one unfolded count left standing in the `--emit=hir` dump.
    Keep,
}

/// Fold every literal arithmetic tree in `program` to a single `IntLiteral`.
///
/// # What the returned [`Changed`] means here
///
/// Not "did anything fold" — that would be `Yes` on nearly every program and
/// would arm this pass's invalidation for folds nothing downstream reads. The
/// verdict is narrower and matches exactly what the row declares it destroys:
/// **`Yes` when a fold made an allocation's element count or fill value
/// constant.** Under [`AllocationOperands::Keep`] no allocation operand moves,
/// so the verdict is always `No`.
///
/// That is the one rewrite here another pass draws a conclusion from.
/// `hir_analyses::alloc_routing` reads both through `const_count` (an
/// `as_int_literal`) and `byte_replicable_fill_byte`, and picks the allocation
/// tier from them — including `StackAlloca`, which needs no free at all. Turning
/// `new T[2 * 4]` into `new T[8]` can therefore move a buffer from the
/// heap to the frame, and a drop plan already drawn against the heap then frees a
/// frame address. Every other fold leaves the tier where it was.
pub(in crate::hir_passes) fn fold_program(
    program: &mut HirProgram,
    lets: LetPropagation,
    allocations: AllocationOperands,
) -> Changed {
    let mut folder = ConstFolder {
        froze_an_allocation: false,
        lets,
        allocations,
        written: HashSet::new(),
        constants: HashMap::new(),
        globals: integer_globals(program),
    };
    folder.visit_program(program);
    match allocations {
        AllocationOperands::Fold if folder.froze_an_allocation => Changed::Yes,
        AllocationOperands::Fold => Changed::No,
        AllocationOperands::Keep => {
            // The skip in the visitor is what makes the row's `FactSet::NONE`
            // true, so it is checked rather than trusted: an edit that reaches an
            // allocation operand from another arm would otherwise restore a stale
            // plan in release with only this line to have said so.
            debug_assert!(
                !folder.froze_an_allocation,
                "the allocation-preserving fold froze an allocation operand — the row declares it destroys nothing, and the drop plan is drawn"
            );
            Changed::No
        }
    }
}

/// Whether an allocation node's tier-deciding operands are constant.
///
/// `None` for any expression that is not one of the two allocation shapes whose
/// count is an expression a fold can reach. `ArrayInit`'s count is its literal
/// element list and `ArenaAlloc`'s size is a runtime value — neither has a
/// subtree this pass could turn into a literal.
///
/// Literalness rather than the analysis's own `const_count` /
/// `byte_replicable_fill_byte`: those live in `hir_analyses` and a transform
/// reaching into an analysis to re-ask its question is the drift this repo
/// spends its watchdogs on. Being a literal is the precondition both of them
/// start from, so this answers the same question one step earlier — and errs
/// toward reporting, which for a detector is the direction that keeps a real
/// change from passing unnoticed.
fn allocation_operands_are_constant(expr: &HirExpr) -> Option<AllocOperands> {
    match &expr.kind {
        HirExprKind::ArrayRepeat { value, count, .. } => Some(AllocOperands {
            count: count.as_int_literal().is_some(),
            fill: value.as_literal().is_some(),
        }),
        HirExprKind::NewArray(m) => Some(AllocOperands {
            count: m.count.as_int_literal().is_some(),
            // `new T[n]` has no fill operand. Reported as already constant
            // so it can never register a transition — there is nothing here for
            // a fold to freeze.
            fill: true,
        }),
        _ => None,
    }
}

/// Which of an allocation's tier-deciding operands are already constant.
#[derive(Clone, Copy)]
struct AllocOperands {
    count: bool,
    fill: bool,
}

struct ConstFolder {
    /// Set when a fold made an allocation's count or fill value constant — the
    /// only rewrite this pass performs that a later pass draws a conclusion
    /// from, and therefore the whole of its [`Changed`] verdict.
    froze_an_allocation: bool,
    /// How far the local substitution reaches.
    lets: LetPropagation,
    /// Whether an allocation's tier-deciding operands may be folded.
    allocations: AllocationOperands,
    /// The locals the current body writes — empty and unused under
    /// [`LetPropagation::ConstOnly`]. Recomputed per function / lambda beside
    /// [`Self::constants`], so a stale set from a previous body cannot admit a
    /// binding this one reassigns.
    written: HashSet<LocalId>,
    /// Local bindings declared `const x : iN = <const-foldable>`
    /// inside the current function. `Local(id)` references are
    /// substituted with the recorded literal so consumers see the
    /// constant directly. The map is reset per function so an id
    /// from a previous body can't bleed across.
    constants: HashMap<LocalId, i128>,
    /// The value of every integer global, read once before the bodies are
    /// rewritten. Every global is a compile-time constant: `HirLValue` has no
    /// `Global` variant.
    globals: HashMap<GlobalId, i128>,
}

impl ConstFolder {
    /// Reset the per-body state for the body about to be walked.
    ///
    /// A lambda is walked apart from its enclosing function and is its own
    /// scope: the outer const-bound locals must not leak into it, and a capture
    /// the enclosing function never writes may still be written in the lambda.
    fn enter_body(&mut self, body: &HirBlock) {
        self.constants.clear();
        self.written = if self.lets.substitutes() {
            body.binding_writes().locals
        } else {
            HashSet::new()
        };
    }
}

impl HirVisitMut for ConstFolder {
    fn visit_function(&mut self, function: &mut HirFunction) {
        self.enter_body(&function.body);
        walk_hir_function_mut(self, function);
    }

    fn visit_lambda(&mut self, lambda: &mut axle_hir::program::HirLambda) {
        self.enter_body(&lambda.body);
        visitor::walk_hir_lambda_mut(self, lambda);
    }

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Walk children first so a `const x = …` init folds before it is
        // recorded; otherwise `const a = 2 + 3; const b = a;` could not fold
        // `b` in one pass.
        visitor::walk_hir_stmt_mut(self, stmt);
        let written = self.lets.substitutes().then_some(&self.written);
        record_const_local_binding(stmt, written, &mut self.constants);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // `&local`: substituting the literal makes `AddrOf(IntLiteral)`, the
        // address of a non-lvalue codegen cannot lower. A `Local` has no rvalue
        // children to fold, so skipping the walk is safe; `&arr[i]` is not a
        // `Local` and still folds its sub-expressions.
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            if matches!(inner.kind, HirExprKind::Local(_)) {
                return;
            }
        }

        // An allocation whose operands must not move: skip the subtree whole,
        // before the walk and before the substitution, since substituting `n`
        // for its literal is itself the freeze.
        if self.allocations == AllocationOperands::Keep
            && allocation_operands_are_constant(expr).is_some()
        {
            return;
        }

        // Read the allocation operands before the walk and again after it. The
        // fold that matters happens while visiting the *count* child, so the
        // node itself is the only place both sides of that change are visible.
        let before = allocation_operands_are_constant(expr);

        // Walk children first: folding bottom-up simplifies inner sub-trees
        // before outer evaluation, so `(2 + 3) + dynamic` still folds its inner
        // add when the outer one cannot collapse.
        walk_hir_expr_mut(self, expr);
        substitute_const_local(expr, &self.constants);
        if self.lets.substitutes() {
            substitute_const_global(expr, &self.globals);
        }
        try_fold_in_place(expr);
        if let (Some(was), Some(now)) = (before, allocation_operands_are_constant(expr)) {
            // Only a `None → Some` transition counts. An operand that was
            // already constant tells `alloc_routing` what it always told it.
            self.froze_an_allocation |= (!was.count && now.count) || (!was.fill && now.fill);
        }
    }
}

/// If `stmt` is `const x : iN = <const-foldable>`, remember the value so
/// subsequent `Local(x)` references can fold to the literal.
///
/// The init need not be a bare literal: any tree [`int_eval::try_eval`]
/// can evaluate qualifies — `const K = 2 * 8` records `16`.
///
/// `try_eval` applies the same overflow / div-by-zero rules as the fold, and
/// the value must fit the binding's declared integer type, so the substituted
/// literal is bit-identical to the value the running program would hold.
fn record_const_local_binding(
    stmt: &HirStmt,
    never_written: Option<&HashSet<LocalId>>,
    out: &mut HashMap<LocalId, i128>,
) {
    let HirStmtKind::VariableDecl(d) = &stmt.kind else {
        return;
    };
    // Substituting is what the caller asked for by passing the write set; the
    // editor path passes `None` and substitutes no local at all, because a name
    // replaced by its literal is a name its span index no longer holds.
    let substituting = never_written.is_some();
    // A `let` integer qualifies outright — sema rejects re-binding it (E0004)
    // and an integer has nothing else to write, so nothing has to be proved.
    // A `var` qualifies
    // only when the body is shown never to write it, the same guarantee
    // arrived at by proof instead of by declaration.
    let declared_immutable = substituting && matches!(d.mutability, Mutability::Immutable);
    let proven_unwritten = never_written.is_some_and(|w| !w.contains(&d.local));
    if !declared_immutable && !proven_unwritten {
        return;
    }
    let Some(init) = &d.init else {
        return;
    };
    if !d.ty.is_integer() {
        return;
    }
    let Some(value) = int_eval::try_eval(init) else {
        return;
    };
    if !int_eval::limits::fits(value, &d.ty) {
        return;
    }
    out.insert(d.local, value);
}

/// Replace a `Local(id)` reference with its recorded literal when
/// the binding was a `const`-folded constant. No-op otherwise.
fn substitute_const_local(expr: &mut HirExpr, constants: &HashMap<LocalId, i128>) {
    let HirExprKind::Local(id) = expr.kind else {
        return;
    };
    let Some(&value) = constants.get(&id) else {
        return;
    };
    set_literal_if_fits(expr, value);
}

/// Overwrite `expr` with the literal `value` when `expr` is an integer and the
/// value fits its type. An out-of-range literal would silently change the
/// program's meaning, so the original tree stays for the let-binding overflow
/// check (or codegen) to report at the right span.
fn set_literal_if_fits(expr: &mut HirExpr, value: i128) {
    if expr.ty.is_integer() && int_eval::limits::fits(value, &expr.ty) {
        expr.kind = HirExprKind::IntLiteral(value);
    }
}

/// The integer globals' values, keyed by id — what [`substitute_const_global`]
/// reads while the bodies it rewrites are borrowed mutably.
fn integer_globals(program: &HirProgram) -> HashMap<GlobalId, i128> {
    program
        .globals
        .iter()
        .filter_map(|global| match global.init {
            HirConstValue::Int(value) => Some((global.id, value)),
            _ => None,
        })
        .collect()
}

/// Replace an integer global read with the constant it names, under the same
/// fit rule as a local: the literal must be the value the program would load.
fn substitute_const_global(expr: &mut HirExpr, globals: &HashMap<GlobalId, i128>) {
    let HirExprKind::Global(id) = expr.kind else {
        return;
    };
    let Some(&value) = globals.get(&id) else {
        return;
    };
    set_literal_if_fits(expr, value);
}

/// Replace `expr` with a single `IntLiteral` when [`int_eval::try_eval`]
/// can produce a value AND the expression's HIR type is one of the
/// integer types we trust the literal-with-target lowerer to widen
/// later. Float / non-numeric branches fall through unchanged.
fn try_fold_in_place(expr: &mut HirExpr) {
    if !expr.ty.is_integer() {
        return;
    }
    if matches!(expr.kind, HirExprKind::IntLiteral(_)) {
        return;
    }
    let Some(value) = int_eval::try_eval(expr) else {
        return;
    };
    set_literal_if_fits(expr, value);
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ops::{ArithOp, BitOp, CompoundOp, IncDecOp, UnaryOp};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{HirFunctionKind, SlotClass};

    use axle_hir::expr::{HirArithBinary, HirBitBinary, HirLValue, HirUnaryExpr};
    use axle_hir::program::HirGlobal;

    use super::*;

    /// A folder driven directly by a test: no integer globals, and allocation
    /// operands kept, so the walk answers for the expressions it is handed.
    fn folder_with(lets: LetPropagation) -> ConstFolder {
        ConstFolder {
            froze_an_allocation: false,
            lets,
            allocations: AllocationOperands::Keep,
            written: HashSet::new(),
            constants: HashMap::new(),
            globals: HashMap::new(),
        }
    }

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        )
    }

    #[test]
    fn literal_arith_collapses() {
        let mut e = add(lit(2), lit(3));
        try_fold_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(5)));
    }

    #[test]
    fn nested_literal_arith_collapses() {
        // (2 + 3) + 4 → walk_mut folds (2+3) → 5, then 5+4 → 9.
        let mut e = add(add(lit(2), lit(3)), lit(4));
        folder_with(LetPropagation::ConstOnly).visit_expr(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(9)));
    }

    #[test]
    fn overflow_skips_fold() {
        // i8::MAX + 1 = 128 doesn't fit i8 — leave the tree alone.
        let mut e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I8,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I8,
                    HirExprKind::IntLiteral(127),
                )),
                rhs: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I8,
                    HirExprKind::IntLiteral(1),
                )),
                unified_ty: HirType::I8,
                exactness: Default::default(),
            }),
        );
        try_fold_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    fn binop(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        )
    }

    #[test]
    fn intermediate_overflow_skips_fold() {
        // `(100000 * 100000) / 100000 : i32`. The final quotient (100000)
        // fits i32, but the product overflows i32 and wraps at runtime, so
        // the tree must be left intact — folding to 100000 would diverge
        // from the running program's 14100.
        let inner = binop(ArithOp::Mul, lit(100_000), lit(100_000));
        let mut e = binop(ArithOp::Div, inner, lit(100_000));
        try_fold_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn already_a_literal_is_left_alone() {
        let mut e = lit(42);
        try_fold_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(42)));
    }

    /// `const K : i32 = 2 * 8;` — a const-foldable arithmetic init (not a
    /// bare literal) records its evaluated value so later `Local(K)`
    /// references can fold to `16`.
    #[test]
    fn record_const_binding_accepts_foldable_arith_init() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::stmt::HirVariableDecl;
        let stmt = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(3),
                name: "K".into(),
                ty: HirType::I32,
                init: Some(binop(ArithOp::Mul, lit(2), lit(8))),
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        );
        let mut map = HashMap::new();
        // `Some` is the codegen path: it hands in the set of written bindings,
        // and only then is an immutable binding's value recorded. The editor
        // path passes `None` and substitutes no local at all, because a name
        // replaced by its literal is a name its span index no longer holds.
        let unwritten = HashSet::new();
        record_const_local_binding(&stmt, Some(&unwritten), &mut map);
        assert_eq!(map.get(&LocalId::new(3)), Some(&16));
    }

    /// A foldable init whose value overflows the binding's declared type is
    /// NOT recorded — `const K : i8 = 100 + 100` (200) would miscompile any
    /// `Local(K)` substitution, so the fits-gate refuses it.
    #[test]
    fn record_const_binding_rejects_out_of_range_init() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::stmt::HirVariableDecl;
        let i8_lit = |v: i128| {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I8,
                HirExprKind::IntLiteral(v),
            )
        };
        let init = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I8,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(i8_lit(100)),
                rhs: Box::new(i8_lit(100)),
                unified_ty: HirType::I8,
                exactness: Default::default(),
            }),
        );
        let stmt = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(5),
                name: "K".into(),
                ty: HirType::I8,
                init: Some(init),
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        );
        let mut map = HashMap::new();
        record_const_local_binding(&stmt, None, &mut map);
        assert!(
            !map.contains_key(&LocalId::new(5)),
            "out-of-range const must not record"
        );
    }

    #[test]
    fn const_local_reference_substitutes_to_literal() {
        use axle_hir_core::ids::LocalId;

        // const N = 21; let x = N + 14;
        // After fold, the body's `Local(N) + 14` should collapse to
        // `IntLiteral(35)`.
        use axle_hir::program::HirLocal;
        use axle_hir::stmt::HirVariableDecl;
        let n_id = LocalId::new(0);
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local: n_id,
                    name: "N".into(),
                    ty: HirType::I32,
                    init: Some(lit(21)),
                    mutability: Mutability::Immutable,
                }),
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Return(Some(add(
                    HirExpr::new(
                        HirNodeId::new(0),
                        Span::dummy(),
                        HirType::I32,
                        HirExprKind::Local(n_id),
                    ),
                    lit(14),
                ))),
                Span::dummy(),
            ),
        ];
        let body = axle_hir::stmt::HirBlock::new(stmts, Span::dummy());
        let mut f = axle_hir::program::HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            return_type: HirType::I32,
            body,
            locals: vec![HirLocal {
                id: n_id,
                name: "N".into(),
                ty: HirType::I32,
                span: Span::dummy(),
                slot_class: SlotClass::default(),
                owns_ffi_string: false,
                static_buf_count: None,
                load_nonnull: false,
                ..Default::default()
            }],
            span: Span::dummy(),
            ..Default::default()
        };
        let mut folder = folder_with(LetPropagation::Substitute);
        folder.visit_function(&mut f);
        let HirStmtKind::Return(Some(ret_expr)) = &f.body.stmts[1].kind else {
            panic!("expected return");
        };
        assert!(
            matches!(ret_expr.kind, HirExprKind::IntLiteral(35)),
            "expected IntLiteral(35), got {:?}",
            ret_expr.kind
        );
    }

    /// `let x = 16;` in a block, plus whatever extra statements `more` adds.
    fn block(more: Vec<HirStmt>) -> axle_hir::stmt::HirBlock {
        let mut stmts = vec![HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: axle_hir_core::ids::LocalId::new(0),
                name: "w".into(),
                ty: HirType::I64,
                init: Some(lit(16)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )];
        stmts.extend(more);
        axle_hir::stmt::HirBlock::new(stmts, Span::dummy())
    }

    fn local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(axle_hir_core::ids::LocalId::new(id)),
        )
    }

    fn stmt_of(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn assign_to(id: u32) -> HirStmt {
        stmt_of(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Local(axle_hir_core::ids::LocalId::new(id)),
                value: Box::new(lit(8)),
            }),
        ))
    }

    #[test]
    fn test_binding_writes_is_empty_for_a_binding_nothing_touches() {
        // The admitting case: a `let` read but never written is exactly as
        // constant as a declared `const`, and must be propagated like one.
        assert!(block(vec![stmt_of(local_expr(0))])
            .binding_writes()
            .locals
            .is_empty());
    }

    #[test]
    fn test_binding_writes_catches_a_plain_reassignment() {
        assert!(block(vec![assign_to(0)])
            .binding_writes()
            .locals
            .contains(&LocalId::new(0)));
    }

    #[test]
    fn test_binding_writes_catches_a_write_nested_under_an_expression() {
        // The write is buried in a call argument, so a scan that only looked at
        // statement tails would miss it — descent is the visitor's for exactly
        // this reason.
        let nested = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Block(Box::new(axle_hir::stmt::HirBlock::new(
                vec![assign_to(0)],
                Span::dummy(),
            ))),
        );
        assert!(block(vec![stmt_of(nested)])
            .binding_writes()
            .locals
            .contains(&LocalId::new(0)));
    }

    #[test]
    fn test_binding_writes_catches_inc_dec_and_compound() {
        let inc = stmt_of(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IncDec(axle_hir::expr::HirIncDecExpr {
                exactness: Default::default(),
                target: HirLValue::Local(axle_hir_core::ids::LocalId::new(0)),
                op: IncDecOp::PostInc,
            }),
        ));
        assert!(block(vec![inc])
            .binding_writes()
            .locals
            .contains(&LocalId::new(0)));

        let compound = stmt_of(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
                exactness: Default::default(),
                target: HirLValue::Local(axle_hir_core::ids::LocalId::new(0)),
                op: CompoundOp::Arith(ArithOp::Add),
                value: Box::new(lit(1)),
            }),
        ));
        assert!(block(vec![compound])
            .binding_writes()
            .locals
            .contains(&LocalId::new(0)));
    }

    #[test]
    fn test_binding_writes_catches_an_address_taken_binding() {
        // `&w` hands the address out; anything may write through it, so the
        // binding is no longer knowably constant even with no visible store.
        let addr = stmt_of(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::AddrOf(Box::new(local_expr(0))),
        ));
        assert!(block(vec![addr])
            .binding_writes()
            .locals
            .contains(&LocalId::new(0)));
    }

    #[test]
    fn test_record_const_local_binding_admits_a_let_only_when_unwritten() {
        // The gate itself, both ways round. A `let` is recorded when the scan
        // says the body never writes it, and refused when it does — refusing is
        // what keeps a written binding from being replaced by a value the
        // running program may not hold.
        let decl = block(vec![]).stmts.remove(0);
        let unwritten: HashSet<LocalId> = HashSet::new();
        let mut out = HashMap::new();
        record_const_local_binding(&decl, Some(&unwritten), &mut out);
        assert_eq!(out.get(&LocalId::new(0)), Some(&16));

        let written: HashSet<LocalId> = HashSet::from([LocalId::new(0)]);
        let mut out = HashMap::new();
        record_const_local_binding(&decl, Some(&written), &mut out);
        assert!(out.is_empty());

        // And with propagation off entirely, a `let` is never recorded.
        let mut out = HashMap::new();
        record_const_local_binding(&decl, None, &mut out);
        assert!(out.is_empty());
    }
    /// An `ArrayRepeat` whose count is a foldable tree, wrapped in a function so
    /// `fold_program` reaches it the way it reaches real code.
    fn program_with_array_repeat(count: HirExpr) -> HirProgram {
        use axle_hir::program::HirFunction;
        use axle_hir::stmt::HirBlock;
        let repeat = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArrayRepeat {
                value: Box::new(lit(0)),
                count: Box::new(count),
                uninit_ok: false,
                strategy: Default::default(),
                fill_byte: None,
                headered: false,
                count_proof: Default::default(),
                data_init: Default::default(),
            },
        );
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(repeat), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        });
        program
    }

    /// Freezing an allocation's count is the one fold that arms this pass's
    /// invalidation, so it is the one that must answer `Yes`.
    #[test]
    fn test_folding_an_allocation_count_reports_changed() {
        let mut program = program_with_array_repeat(add(lit(2), lit(4)));
        assert_eq!(
            fold_program(
                &mut program,
                LetPropagation::ConstOnly,
                AllocationOperands::Fold
            ),
            Changed::Yes
        );
    }

    /// The run after the drop plan is drawn keeps the count a tier reads, and
    /// reports no change, so the plan it was drawn against stays true.
    #[test]
    fn test_keep_allocations_leaves_an_allocation_count_standing() {
        let mut program = program_with_array_repeat(add(lit(2), lit(4)));
        assert_eq!(
            fold_program(
                &mut program,
                LetPropagation::ConstOnly,
                AllocationOperands::Keep
            ),
            Changed::No
        );
        let HirStmtKind::Expression(repeat) = &program.functions[0].body.stmts[0].kind else {
            panic!("the body is the one allocation statement");
        };
        let HirExprKind::ArrayRepeat { count, .. } = &repeat.kind else {
            panic!("the statement is an array repeat");
        };
        assert!(
            count.as_int_literal().is_none(),
            "a kept allocation count must not be frozen: {:?}",
            count.kind
        );
    }

    /// A count that was already a literal is not a transition: `alloc_routing`
    /// reads exactly what it would have read without this pass. Reporting `Yes`
    /// here would clear the drop plan on every program holding a fixed-size
    /// array, which is most of them — the false report that would make the
    /// guard useless.
    #[test]
    fn test_an_already_constant_count_reports_unchanged() {
        let mut program = program_with_array_repeat(lit(8));
        assert_eq!(
            fold_program(
                &mut program,
                LetPropagation::ConstOnly,
                AllocationOperands::Fold
            ),
            Changed::No
        );
    }

    /// And a fold with no allocation in sight reports unchanged, however much it
    /// rewrote. `Changed` here means "the fact I declared is now stale", not
    /// "I did something".
    #[test]
    fn test_folding_ordinary_arithmetic_reports_unchanged() {
        use axle_hir::program::HirFunction;
        use axle_hir::stmt::HirBlock;
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(add(lit(2), lit(3)))),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            ..Default::default()
        });
        assert_eq!(
            fold_program(
                &mut program,
                LetPropagation::ConstOnly,
                AllocationOperands::Fold
            ),
            Changed::No
        );
        // The fold still happened — otherwise the assertion above would hold for
        // a pass that did nothing at all.
        let HirStmtKind::Return(Some(ret)) = &program.functions[0].body.stmts[0].kind else {
            panic!("expected a return");
        };
        assert_eq!(ret.as_int_literal(), Some(5));
    }

    /// A program whose body is `let w = 16;` followed by an expression that
    /// reads `w` — the shape the two propagation modes answer differently.
    fn program_reading_an_unwritten_let() -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            body: block(vec![stmt_of(local_expr(0))]),
            span: Span::dummy(),
            ..Default::default()
        });
        program
    }

    /// The statement the folder leaves behind for `w`, as it now reads.
    fn tail_of(program: &HirProgram) -> &HirExprKind {
        let HirStmtKind::Expression(e) = &program.functions[0].body.stmts[1].kind else {
            panic!("the second statement is the read of `w`");
        };
        &e.kind
    }

    /// `Substitute` stands a provably-unwritten `let` in for its literal: the
    /// two spellings mean the same constant, so they must compile to the same
    /// facts.
    #[test]
    fn test_let_propagation_substitute_replaces_an_unwritten_binding() {
        let mut program = program_reading_an_unwritten_let();
        let _ = fold_program(
            &mut program,
            LetPropagation::Substitute,
            AllocationOperands::Fold,
        );
        assert!(
            matches!(tail_of(&program), HirExprKind::IntLiteral(16)),
            "an unwritten `let` is as constant as a declared `const`: {:?}",
            tail_of(&program)
        );
    }

    /// `ConstOnly` leaves the identifier standing. That is the editor's trade,
    /// not a weaker fold: a `let` replaced by its literal is a name the span
    /// index no longer holds, so hover and go-to-definition on it resolve to
    /// nothing.
    #[test]
    fn test_let_propagation_const_only_leaves_the_identifier_standing() {
        let mut program = program_reading_an_unwritten_let();
        let _ = fold_program(
            &mut program,
            LetPropagation::ConstOnly,
            AllocationOperands::Fold,
        );
        assert!(
            matches!(tail_of(&program), HirExprKind::Local(_)),
            "the editor path must still see the name the user wrote: {:?}",
            tail_of(&program)
        );
    }

    /// The default rewrites less rather than more, so a caller that has not
    /// thought about which half of the language it is answering for does not
    /// silently take the name away from the editor.
    #[test]
    fn test_let_propagation_defaults_to_const_only() {
        assert_eq!(LetPropagation::default(), LetPropagation::ConstOnly);
    }

    /// Neither mode touches a binding the body writes — the soundness half,
    /// and the one that is the same answer under both.
    #[test]
    fn test_no_let_propagation_mode_substitutes_a_written_binding() {
        for mode in [LetPropagation::Substitute, LetPropagation::ConstOnly] {
            let mut program = HirProgram::new();
            program.push_function(HirFunction {
                id: FunctionId::new(0),
                name: "f".into(),
                kind: HirFunctionKind::Free,
                body: block(vec![assign_to(0), stmt_of(local_expr(0))]),
                span: Span::dummy(),
                ..Default::default()
            });
            let _ = fold_program(&mut program, mode, AllocationOperands::Fold);
            let HirStmtKind::Expression(e) = &program.functions[0].body.stmts[2].kind else {
                panic!("the third statement is the read of `w`");
            };
            assert!(
                matches!(e.kind, HirExprKind::Local(_)),
                "{mode:?} substituted a binding the body reassigns: {:?}",
                e.kind
            );
        }
    }

    /// A body whose one statement reads global `0`, typed `ty`, declared with
    /// `init`.
    fn program_reading_a_global(ty: HirType, init: axle_hir::program::HirConstValue) -> HirProgram {
        let mut program = HirProgram::new();
        program.globals.push(HirGlobal {
            id: axle_hir_core::ids::GlobalId::new(0),
            name: "N".into(),
            ty: ty.clone(),
            init,
            span: Span::dummy(),
        });
        let read = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Global(axle_hir_core::ids::GlobalId::new(0)),
        );
        program.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            body: axle_hir::stmt::HirBlock::new(vec![stmt_of(read)], Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        });
        program
    }

    fn only_expr(program: &HirProgram) -> &HirExprKind {
        let HirStmtKind::Expression(e) = &program.functions[0].body.stmts[0].kind else {
            panic!("the only statement is the global read");
        };
        &e.kind
    }

    #[test]
    fn test_substitute_integer_global_becomes_its_literal() {
        let mut program =
            program_reading_a_global(HirType::I32, axle_hir::program::HirConstValue::Int(64));
        let _ = fold_program(
            &mut program,
            LetPropagation::Substitute,
            AllocationOperands::Fold,
        );
        assert!(matches!(only_expr(&program), HirExprKind::IntLiteral(64)));
    }

    /// The editor keeps the name, as it does for a `let`.
    #[test]
    fn test_const_only_leaves_a_global_read_standing() {
        let mut program =
            program_reading_a_global(HirType::I32, axle_hir::program::HirConstValue::Int(64));
        let _ = fold_program(
            &mut program,
            LetPropagation::ConstOnly,
            AllocationOperands::Fold,
        );
        assert!(matches!(only_expr(&program), HirExprKind::Global(_)));
    }

    #[test]
    fn test_substitute_non_integer_global_is_left_standing() {
        let mut program =
            program_reading_a_global(HirType::F64, axle_hir::program::HirConstValue::Float(1.5));
        let _ = fold_program(
            &mut program,
            LetPropagation::Substitute,
            AllocationOperands::Fold,
        );
        assert!(matches!(only_expr(&program), HirExprKind::Global(_)));
    }

    const NEG_ONE: i128 = -1;
    const FOUR: i128 = 4;
    const FIVE: i128 = 5;
    const SEVEN: i128 = 7;
    const EIGHT: i128 = 8;
    const SIXTEEN: i128 = 16;
    const SIXTY_FOUR: i128 = 64;
    const ONE_HUNDRED: i128 = 100;
    const ONE_TWENTY_SEVEN: i128 = 127;
    const TWENTY_SEVEN: i128 = 27;
    const TWO_HUNDRED: i128 = 200;
    const SHIFT_PAST_I32: i128 = 32;
    const SHIFT_INTO_SIGN_I32: i128 = 31;
    const SHIFT_INTO_SIGN_I64: i128 = 63;
    const I8_MIN: i128 = -128;
    const I32_MIN: i128 = i32::MIN as i128;
    const I32_MAX: i128 = i32::MAX as i128;
    const I64_MIN: i128 = i64::MIN as i128;

    /// An integer literal carried at `ty`, so a fold's result is judged against
    /// the width the program computes in.
    fn lit_at(value: i128, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(value),
        )
    }

    /// `lhs op rhs` computed and typed at `ty`.
    fn arith_at(op: ArithOp, lhs: HirExpr, rhs: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                exactness: Default::default(),
            }),
        )
    }

    /// `lhs op rhs` on a bit or shift operator, typed at `ty`.
    fn bit_at(op: BitOp, lhs: HirExpr, rhs: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::BitBinary(HirBitBinary {
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    /// The kind `e` holds after one in-place fold attempt.
    fn fold_once(mut e: HirExpr) -> HirExprKind {
        try_fold_in_place(&mut e);
        e.kind
    }

    /// `i32::MIN / -1` has no `i32` quotient; the division must stay standing
    /// rather than become a literal the program's own `i32` cannot hold.
    #[test]
    fn test_fold_i32_min_divided_by_negative_one_is_declined() {
        let quotient = arith_at(
            ArithOp::Div,
            lit_at(I32_MIN, HirType::I32),
            lit_at(NEG_ONE, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(quotient), HirExprKind::ArithBinary(_)));
        let halved = arith_at(
            ArithOp::Div,
            lit_at(I32_MIN, HirType::I32),
            lit_at(1, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(halved), HirExprKind::IntLiteral(v) if v == I32_MIN));
    }

    /// Division by a literal zero is left for sema's E0019 to report and never
    /// becomes a folded value.
    #[test]
    fn test_fold_division_by_a_literal_zero_is_declined() {
        let quotient = arith_at(
            ArithOp::Div,
            lit_at(SEVEN, HirType::I32),
            lit_at(0, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(quotient), HirExprKind::ArithBinary(_)));
        let exact = arith_at(
            ArithOp::Div,
            lit_at(SEVEN, HirType::I32),
            lit_at(1, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(exact), HirExprKind::IntLiteral(v) if v == SEVEN));
    }

    /// The remainder by a literal zero is refused in the same way as the quotient.
    #[test]
    fn test_fold_remainder_by_a_literal_zero_is_declined() {
        let remainder = arith_at(
            ArithOp::Mod,
            lit_at(SEVEN, HirType::I32),
            lit_at(0, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(remainder), HirExprKind::ArithBinary(_)));
        let inside = arith_at(
            ArithOp::Mod,
            lit_at(SEVEN, HirType::I32),
            lit_at(EIGHT, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(inside), HirExprKind::IntLiteral(v) if v == SEVEN));
    }

    /// A shift count equal to the operand width is poison at the instruction,
    /// so it is not folded; a count inside the width is.
    #[test]
    fn test_fold_shift_count_at_the_operand_width_is_declined() {
        let past_width = bit_at(
            BitOp::Shl,
            lit_at(1, HirType::I32),
            lit_at(SHIFT_PAST_I32, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(past_width), HirExprKind::BitBinary(_)));
        let inside = bit_at(
            BitOp::Shl,
            lit_at(1, HirType::I32),
            lit_at(FOUR, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(inside), HirExprKind::IntLiteral(v) if v == SIXTEEN));
    }

    /// `1 << 31` over an `i32` is the sign bit, which the instruction produces by
    /// dropping the bit that leaves the width; the fold must produce the same.
    #[test]
    fn test_fold_left_shift_into_the_i32_sign_bit_wraps_to_min() {
        let shifted = bit_at(
            BitOp::Shl,
            lit_at(1, HirType::I32),
            lit_at(SHIFT_INTO_SIGN_I32, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(shifted), HirExprKind::IntLiteral(v) if v == I32_MIN));
    }

    /// The same wrap at the 64-bit width, where the carrier `i128` holds `2^63`
    /// and only the width's own wrap brings it back to `i64::MIN`.
    #[test]
    fn test_fold_left_shift_into_the_i64_sign_bit_wraps_to_min() {
        let shifted = bit_at(
            BitOp::Shl,
            lit_at(1, HirType::I64),
            lit_at(SHIFT_INTO_SIGN_I64, HirType::I64),
            HirType::I64,
        );
        assert!(matches!(fold_once(shifted), HirExprKind::IntLiteral(v) if v == I64_MIN));
    }

    /// `>>>` masks the operand to its width before shifting, so `-1 >>> 1` over an
    /// `i32` is the largest positive `i32`; `>>` keeps the sign and gives `-1`.
    #[test]
    fn test_fold_logical_and_arithmetic_right_shift_differ_on_a_negative_operand() {
        let logical = bit_at(
            BitOp::Ushr,
            lit_at(NEG_ONE, HirType::I32),
            lit_at(1, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(logical), HirExprKind::IntLiteral(v) if v == I32_MAX));
        let arithmetic = bit_at(
            BitOp::Shr,
            lit_at(NEG_ONE, HirType::I32),
            lit_at(1, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(arithmetic), HirExprKind::IntLiteral(v) if v == NEG_ONE));
    }

    /// Unsigned subtraction below zero has no `u32` value; the fold must refuse
    /// it, and an in-range subtraction at the same type still folds.
    #[test]
    fn test_fold_unsigned_underflow_is_declined() {
        let underflow = arith_at(
            ArithOp::Sub,
            lit_at(0, HirType::U32),
            lit_at(1, HirType::U32),
            HirType::U32,
        );
        assert!(matches!(fold_once(underflow), HirExprKind::ArithBinary(_)));
        let in_range = arith_at(
            ArithOp::Sub,
            lit_at(5, HirType::U32),
            lit_at(1, HirType::U32),
            HirType::U32,
        );
        assert!(matches!(fold_once(in_range), HirExprKind::IntLiteral(v) if v == FOUR));
    }

    /// A `u8` sum past 255 is not a `u8` value and is not folded, while a sum that
    /// fits the same type is.
    #[test]
    fn test_fold_unsigned_byte_overflow_is_declined() {
        let overflow = arith_at(
            ArithOp::Add,
            lit_at(TWO_HUNDRED, HirType::U8),
            lit_at(ONE_HUNDRED, HirType::U8),
            HirType::U8,
        );
        assert!(matches!(fold_once(overflow), HirExprKind::ArithBinary(_)));
        let fits = arith_at(
            ArithOp::Add,
            lit_at(ONE_HUNDRED, HirType::U8),
            lit_at(TWENTY_SEVEN, HirType::U8),
            HirType::U8,
        );
        assert!(matches!(fold_once(fits), HirExprKind::IntLiteral(v) if v == ONE_TWENTY_SEVEN));
    }

    /// An intermediate that leaves its `i8` operation width makes the whole tree
    /// refuse to fold, because the running program wraps that intermediate. The
    /// same tree with an in-width intermediate folds.
    #[test]
    fn test_fold_intermediate_overflow_at_i8_is_declined() {
        let within = arith_at(
            ArithOp::Sub,
            arith_at(
                ArithOp::Add,
                lit_at(ONE_HUNDRED, HirType::I8),
                lit_at(TWENTY_SEVEN, HirType::I8),
                HirType::I8,
            ),
            lit_at(TWENTY_SEVEN, HirType::I8),
            HirType::I8,
        );
        assert!(matches!(fold_once(within), HirExprKind::IntLiteral(v) if v == ONE_HUNDRED));
        let past = arith_at(
            ArithOp::Sub,
            arith_at(
                ArithOp::Add,
                lit_at(ONE_HUNDRED, HirType::I8),
                lit_at(ONE_HUNDRED, HirType::I8),
                HirType::I8,
            ),
            lit_at(ONE_HUNDRED, HirType::I8),
            HirType::I8,
        );
        assert!(matches!(fold_once(past), HirExprKind::ArithBinary(_)));
    }

    /// `-i32::MIN` has no `i32` value; the negation must stay a program operation.
    #[test]
    fn test_fold_negation_of_i32_min_is_declined() {
        let negated = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::Neg,
                operand: Box::new(lit_at(I32_MIN, HirType::I32)),
            }),
        );
        assert!(matches!(fold_once(negated), HirExprKind::Unary(_)));
    }

    /// Float arithmetic is never folded by this pass; the same shape at an integer
    /// type does fold, so the float refusal is the type gate and not a dead pass.
    #[test]
    fn test_fold_float_typed_arithmetic_is_left_standing() {
        let float_sum = arith_at(
            ArithOp::Add,
            lit_at(2, HirType::F64),
            lit_at(3, HirType::F64),
            HirType::F64,
        );
        assert!(matches!(fold_once(float_sum), HirExprKind::ArithBinary(_)));
        let int_sum = arith_at(
            ArithOp::Add,
            lit_at(2, HirType::I32),
            lit_at(3, HirType::I32),
            HirType::I32,
        );
        assert!(matches!(fold_once(int_sum), HirExprKind::IntLiteral(v) if v == FIVE));
    }

    /// `&x` names the binding's storage, so substituting its literal would take
    /// the address of a non-lvalue; a bare read of the same constant still folds.
    #[test]
    fn test_substitute_address_taken_local_is_left_standing() {
        let mut folder = folder_with(LetPropagation::Substitute);
        folder.constants.insert(LocalId::new(0), SIXTEEN);
        let mut address = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::AddrOf(Box::new(local_expr(0))),
        );
        folder.visit_expr(&mut address);
        assert!(matches!(
            &address.kind,
            HirExprKind::AddrOf(inner) if matches!(inner.kind, HirExprKind::Local(_))
        ));
        let mut bare = local_expr(0);
        folder.visit_expr(&mut bare);
        assert!(matches!(bare.kind, HirExprKind::IntLiteral(v) if v == SIXTEEN));
    }

    /// A global whose value does not fit its declared type is not substituted;
    /// an in-range global of the same type is.
    #[test]
    fn test_substitute_out_of_range_global_is_left_standing() {
        let mut out_of_range = program_reading_a_global(
            HirType::I8,
            axle_hir::program::HirConstValue::Int(TWO_HUNDRED),
        );
        let _ = fold_program(
            &mut out_of_range,
            LetPropagation::Substitute,
            AllocationOperands::Fold,
        );
        assert!(matches!(only_expr(&out_of_range), HirExprKind::Global(_)));
        let mut in_range = program_reading_a_global(
            HirType::I8,
            axle_hir::program::HirConstValue::Int(ONE_HUNDRED),
        );
        let _ = fold_program(
            &mut in_range,
            LetPropagation::Substitute,
            AllocationOperands::Fold,
        );
        assert!(matches!(only_expr(&in_range), HirExprKind::IntLiteral(v) if *v == ONE_HUNDRED));
    }

    /// `16 * 8` at `i8` is `128`, which the type cannot hold.
    #[test]
    fn test_fold_i8_multiplication_overflow_is_declined() {
        let product = arith_at(
            ArithOp::Mul,
            lit_at(SIXTEEN, HirType::I8),
            lit_at(EIGHT, HirType::I8),
            HirType::I8,
        );
        assert!(matches!(fold_once(product), HirExprKind::ArithBinary(_)));
    }

    /// The logical shift of `i8::MIN` masks to the eight bits first, so it yields
    /// `64`; without the mask the arithmetic result `-64` would be folded.
    #[test]
    fn test_fold_logical_right_shift_at_i8_masks_the_sign_bit() {
        let logical = bit_at(
            BitOp::Ushr,
            lit_at(I8_MIN, HirType::I8),
            lit_at(1, HirType::I8),
            HirType::I8,
        );
        assert!(matches!(fold_once(logical), HirExprKind::IntLiteral(v) if v == SIXTY_FOUR));
    }
}
