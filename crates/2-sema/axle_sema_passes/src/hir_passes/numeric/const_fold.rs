//! HIR constant-folding pass.
//!
//! Walks every [`HirExpr`] after lowering and replaces pure literal arithmetic
//! trees with their evaluated `IntLiteral`, and a conversion of a constant into
//! a float with the float constant. The integer work is delegated to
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
use axle_hir::program::{HirConstValue, HirFunction, HirLambda, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{self, HirVisitMut};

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
    /// The codegen path: a constant global and its literal name the same value,
    /// so a loop bound written either way must reach the vectoriser and the
    /// bounds hoist as the same fact.
    Substitute,
    /// Leave every local identifier standing and fold only the arithmetic
    /// around it.
    ///
    /// The editor path: a binding replaced by its literal is a name the span
    /// index does not hold, so hover and go-to-definition on it resolve to
    /// nothing — the same trade the `dce` / `peephole` / `licm` toggles make
    /// for the LSP.
    ///
    /// The default, so a caller that has not thought about it rewrites less
    /// rather than more.
    #[default]
    ConstOnly,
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

/// Fold the constants of `program`: a literal arithmetic tree to one `IntLiteral`,
/// a conversion of a constant into a float to one float literal, and, when
/// `lets` asks for it, a read of a constant local or global to its value.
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
        globals: match lets {
            LetPropagation::Substitute => integer_globals(program),
            LetPropagation::ConstOnly => HashMap::new(),
        },
    };
    folder.visit_program(program);

    // The visitor's skip is what makes the `Keep` row's `FactSet::NONE` true, so
    // it is checked rather than trusted: an edit that reaches an allocation
    // operand from another arm would otherwise restore a stale plan in release
    // with only this line to have said so.
    debug_assert!(
        allocations == AllocationOperands::Fold || !folder.froze_an_allocation,
        "the allocation-preserving fold froze an allocation operand — the row declares it destroys nothing, and the drop plan is drawn"
    );
    match folder.froze_an_allocation {
        true => Changed::Yes,
        false => Changed::No,
    }
}

/// Which of an allocation's tier-deciding operands are constant right now.
#[derive(Debug, Clone, Copy)]
struct OperandConstness {
    /// The element count is an integer literal.
    count: bool,
    /// The fill value is a literal.
    fill: bool,
}

impl OperandConstness {
    /// The operands of `expr` when it is one of the two allocation shapes whose
    /// count is an expression a fold can reach, `None` for any other node.
    /// `ArrayInit`'s count is its literal element list and `ArenaAlloc`'s size
    /// is a runtime value: neither has a subtree this pass could turn into a
    /// literal.
    ///
    /// Literalness rather than the analysis's own `const_count` /
    /// `byte_replicable_fill_byte`: those live in `hir_analyses` and a transform
    /// reaching into an analysis to re-ask its question is the drift this repo
    /// spends its watchdogs on. Being a literal is the precondition both of them
    /// start from, so this answers the same question one step earlier, and errs
    /// toward reporting, which for a detector keeps a real change from passing
    /// unnoticed.
    fn of(expr: &HirExpr) -> Option<OperandConstness> {
        if let HirExprKind::ArrayRepeat { value, count, .. } = &expr.kind {
            return Some(OperandConstness {
                count: count.as_int_literal().is_some(),
                fill: value.as_literal().is_some(),
            });
        }
        if let HirExprKind::NewArray(new_array) = &expr.kind {
            return Some(OperandConstness {
                count: new_array.count.as_int_literal().is_some(),
                // `new T[n]` has no fill operand. Reported as already constant
                // so it can never register a transition: there is nothing here
                // for a fold to freeze.
                fill: true,
            });
        }
        None
    }

    /// Whether `now` has an operand constant that `self` did not.
    ///
    /// Only a `None → Some` transition counts: an operand that was already
    /// constant tells `alloc_routing` what it always told it.
    fn gains_a_constant_in(self, now: OperandConstness) -> bool {
        (!self.count && now.count) || (!self.fill && now.fill)
    }
}

/// The folding visitor: one instance walks the whole program, resetting its
/// per-body tables at every function and lambda.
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
    /// The integer locals the current body binds to a constant, by id. A read
    /// of one is replaced by the value. Reset with every body, because local
    /// ids restart in each.
    constants: HashMap<LocalId, i128>,
    /// The value of every integer global, read once before the bodies are
    /// rewritten. Every global is a compile-time constant: `HirLValue` has no
    /// `Global` variant.
    ///
    /// Like [`Self::constants`], empty under [`LetPropagation::ConstOnly`]:
    /// replacing a read is what that mode refuses, so neither table is ever
    /// filled and a lookup in them is the whole of the check.
    globals: HashMap<GlobalId, i128>,
}

impl ConstFolder {
    /// Reset the per-body state for the body about to be walked.
    ///
    /// A function and a lambda are each their own scope: local ids restart in
    /// every body, so neither the constants nor the write set of the one walked
    /// before apply to the next.
    fn enter_body(&mut self, body: &HirBlock) {
        self.constants.clear();
        self.written = match self.lets {
            LetPropagation::Substitute => body.binding_writes().locals,
            LetPropagation::ConstOnly => HashSet::new(),
        };
    }

    /// Whether `expr` and everything under it stays as written.
    fn leaves_untouched(&self, expr: &HirExpr) -> bool {
        self.keeps_allocation(expr) || expr.is_address_of_local()
    }

    /// An allocation under [`AllocationOperands::Keep`] is skipped whole, before
    /// the walk and before the substitution, since substituting `n` for its
    /// literal is itself the freeze.
    fn keeps_allocation(&self, expr: &HirExpr) -> bool {
        self.allocations == AllocationOperands::Keep && OperandConstness::of(expr).is_some()
    }

    /// Rewrite `expr` itself, its children already folded: a constant local or
    /// global read, an evaluable integer tree, a conversion of a constant into
    /// a float.
    fn fold_node(&self, expr: &mut HirExpr) {
        substitute_const_local(expr, &self.constants);
        substitute_const_global(expr, &self.globals);
        try_fold_in_place(expr);
        fold_literal_float_cast(expr);
    }
}

impl HirVisitMut for ConstFolder {
    fn visit_function(&mut self, function: &mut HirFunction) {
        self.enter_body(&function.body);
        visitor::walk_hir_function_mut(self, function);
    }

    fn visit_lambda(&mut self, lambda: &mut HirLambda) {
        self.enter_body(&lambda.body);
        visitor::walk_hir_lambda_mut(self, lambda);
    }

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Walk children first so a `const x = …` init folds before it is
        // recorded; otherwise `const a = 2 + 3; const b = a;` could not fold
        // `b` in one pass.
        visitor::walk_hir_stmt_mut(self, stmt);
        match self.lets {
            LetPropagation::Substitute => {
                record_const_local_binding(stmt, &self.written, &mut self.constants);
            }
            LetPropagation::ConstOnly => {}
        }
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // `&local` stays whole: substituting the literal makes `AddrOf(IntLiteral)`,
        // the address of a non-lvalue codegen cannot lower. A `Local` has no rvalue
        // children, and `&arr[i]` is not one, so it still folds its sub-expressions.
        if self.leaves_untouched(expr) {
            return;
        }

        // Read the allocation operands before the walk and again after it. The
        // fold that matters happens while visiting the *count* child, so the
        // node itself is the only place both sides of that change are visible.
        let before = OperandConstness::of(expr);

        // Children first, so `(2 + 3) + dynamic` still folds its inner add when
        // the outer one cannot collapse.
        visitor::walk_hir_expr_mut(self, expr);
        self.fold_node(expr);

        if let (Some(was), Some(now)) = (before, OperandConstness::of(expr)) {
            self.froze_an_allocation |= was.gains_a_constant_in(now);
        }
    }
}

/// Record the value an integer `let` or `var` is bound to, when it is a
/// constant: later reads of the local then fold to it.
///
/// The init need not be a bare literal: any tree [`int_eval::try_eval`] can
/// evaluate qualifies, so `const K = 2 * 8` records `16`. `try_eval` applies the
/// same overflow and division rules as the fold, and the value must fit the
/// binding's declared type, so the substituted literal is the value the running
/// program would hold.
///
/// A `let` qualifies outright: sema rejects re-binding it (E0004) and an integer
/// has nothing else to write. A `var` qualifies only when `written` shows the
/// body never writes it, which is the same guarantee reached by proof.
fn record_const_local_binding(
    stmt: &HirStmt,
    written: &HashSet<LocalId>,
    constants: &mut HashMap<LocalId, i128>,
) {
    let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
        return;
    };
    let may_change =
        matches!(decl.mutability, Mutability::Mutable) && written.contains(&decl.local);
    if may_change || !decl.ty.is_integer() {
        return;
    }
    let Some(init) = &decl.init else {
        return;
    };
    let Some(value) = int_eval::try_eval(init) else {
        return;
    };
    if !int_eval::limits::fits(value, &decl.ty) {
        return;
    }
    constants.insert(decl.local, value);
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
        .filter_map(|global| {
            let HirConstValue::Int(value) = global.init else {
                return None;
            };
            Some((global.id, value))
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

/// Replace `expr` with a single `IntLiteral` when [`int_eval::try_eval`] can
/// produce a value that fits its integer type. A float or other non-integer
/// expression is left alone.
fn try_fold_in_place(expr: &mut HirExpr) {
    if !expr.ty.is_integer() {
        return;
    }
    let Some(value) = int_eval::try_eval(expr) else {
        return;
    };
    set_literal_if_fits(expr, value);
}

/// Replace a conversion of a constant into a float with the float constant it
/// converts to.
///
/// Done here and not where the cast is lowered: lowering types a constant
/// expression from the width its context offers, and a literal that already
/// sits at `f32` would then look like one that still has none. By now the
/// widths are settled, so the folded literal is read as the value it is.
fn fold_literal_float_cast(expr: &mut HirExpr) {
    let HirExprKind::Cast(cast) = &expr.kind else {
        return;
    };
    let Some(value) = cast.expr.literal_converted_to_float(&cast.to) else {
        return;
    };
    expr.kind = HirExprKind::FloatLiteral(value);
}

#[cfg(test)]
#[path = "const_fold_tests.rs"]
mod tests;
