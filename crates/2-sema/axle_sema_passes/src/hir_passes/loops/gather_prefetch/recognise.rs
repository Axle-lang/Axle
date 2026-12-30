//! Which indexed reads are a gather this pass can look ahead of.
//!
//! Every clause answers *no* by default: a shape not positively recognised is
//! left alone, which costs a hint and nothing else.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirLenSource;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use axle_sema_decisions::Blocker;
use axle_sema_facts::place::index::IndexClass;
use axle_sema_facts::place::induction::LoopInductions;

/// One recognised gather, with everything the rewrite needs.
///
/// Owned rather than borrowed: the rewrite inserts a statement into the very
/// block the search walked, and the three pieces are re-emitted with fresh node
/// ids anyway.
pub(super) struct Gather {
    /// The table being gathered from — `table` in `table[index[j]]`.
    pub(super) base: HirExpr,
    /// The array the index comes out of.
    pub(super) inner: HirExpr,
    /// The affine index into `inner`, shifted by the distance to build the
    /// lookahead.
    pub(super) affine: HirExpr,
    /// Where the table's element count comes from, copied off the real access.
    ///
    /// The rewrite re-stamps it on the minted node, because codegen's size test reads
    /// it. Re-deriving it from the receiver would be codegen deciding a shape (CONV-001).
    pub(super) base_len: HirLenSource,
    /// Where the index array's element count comes from, copied likewise.
    ///
    /// The lookahead clamp reads `len(index)`. Without a stamp codegen falls back to a
    /// header load, which on a static array reads the bytes below the buffer.
    pub(super) inner_len: HirLenSource,
    /// The table's element type, and the index array's.
    ///
    /// Peeled here, where the clauses refuse a receiver with no element type. There is
    /// no defensible default for a wrong width: it would give a wrong size verdict and a
    /// wrong address, silently.
    pub(super) elem: HirType,
    /// See [`Self::elem`].
    pub(super) index_elem: HirType,
}

/// The first gather in `body`, in the order the walk reaches it.
///
/// One per loop. A second over the same table would ask for a line the first
/// already requested, and one over a different table would double the hint
/// traffic for an unproven win.
///
/// A refusal names the premise the **first candidate** was missing, because
/// that is the read the author most likely meant. A body with no candidate at
/// all is a different answer from one whose candidate fell a premise short, and
/// the two send a reader to different places.
pub(super) fn find(body: &HirBlock, induction: LocalId) -> Result<Gather, Blocker> {
    let mut scan = Scan {
        induction,
        // The hint is prepended to `body`, and the search walks all of `body`
        // — nested blocks included. A receiver declared *within* it is
        // therefore not in scope at the position the hint takes.
        body_locals: body.locals_bound_within(),
        found: None,
        refused: None,
    };
    walk_hir_block(&mut scan, body);

    match (scan.found, scan.refused) {
        (Some(g), _) => Ok(g),
        (None, Some(b)) => Err(b),
        (None, None) => Err(Blocker::NoIndexedReadOverALocalArray),
    }
}

struct Scan {
    induction: LocalId,
    body_locals: HashSet<LocalId>,
    found: Option<Gather>,
    refused: Option<Blocker>,
}

impl HirVisit for Scan {
    /// Descend only through the statements the body runs on its own path.
    ///
    /// The hint sits at `body.stmts[0]`. A gather under a branch would have its index
    /// evaluated on iterations the program never runs it on. That is a different program:
    /// `if (d != 0) { table[index[j / d]] }` would divide by zero from the head of the
    /// body. Unknown statement kinds are not descended into, so a new kind costs a hint.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Expression(e) => self.visit_expr(e),
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = &d.init {
                    self.visit_expr(init);
                }
            }
            _ => {}
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found.is_none() {
            match gather_at(expr, self.induction, &self.body_locals) {
                Some(Ok(g)) => self.found = Some(g),
                Some(Err(b)) => self.refused = self.refused.or(Some(b)),
                None => {}
            }
        }

        // The same rule one level down: an operator that evaluates a child only
        // sometimes puts that child on a path the head of the body is not on.
        if evaluates_a_child_conditionally(&expr.kind) {
            return;
        }
        walk_hir_expr(self, expr);
    }
}

/// Whether `kind` evaluates at least one of its children only on some paths.
///
/// Named positively and kept short, because the list is the interesting part:
/// everything else — arithmetic, casts, indexing, calls, field reads — runs all
/// of its operands whenever it runs at all, so a gather inside one is reached
/// exactly when the enclosing statement is.
fn evaluates_a_child_conditionally(kind: &HirExprKind) -> bool {
    matches!(
        kind,
        HirExprKind::Ternary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::Block(_)
            | HirExprKind::Closure(_)
    )
}

/// The gather `expr` is, if it is one.
///
/// The shape is `table[index[j]]`, with `j` affine in the induction variable. The outer
/// index must be **scattered**, which makes the load worth anticipating. The inner index
/// must be **affine**, so its value at `j + D` can be reached by shifting an expression.
///
/// `table[v]` for a plain local is scattered too, and is refused: there is no `v` at
/// `j + D` to read. `None` when `expr` is not a candidate at all. Otherwise every
/// arithmetic node would file a refusal and bury the real answer in the journal.
fn gather_at(
    expr: &HirExpr,
    induction: LocalId,
    body_locals: &HashSet<LocalId>,
) -> Option<Result<Gather, Blocker>> {
    let HirExprKind::Index(outer) = &expr.kind else {
        return None;
    };

    // Both arrays are named by a bare local, because each is emitted a second
    // time: an expression would be re-evaluated, and may not answer twice.
    if !matches!(outer.receiver.kind, HirExprKind::Local(_)) {
        return None;
    }

    Some(qualify(outer, induction, body_locals))
}

/// The premises a candidate read must supply, in the order a reader would ask
/// them. The first one missing is the answer.
fn qualify(
    outer: &axle_hir::expr::HirIndexExpr,
    induction: LocalId,
    body_locals: &HashSet<LocalId>,
) -> Result<Gather, Blocker> {
    // Scattered — an affine walk is already prefetched by the hardware, so the
    // instruction would cost without buying anything back.
    let own = LoopInductions::own(induction);

    if own.class_of(&outer.idx) != IndexClass::Scattered {
        return Err(Blocker::AccessAlreadyWalksInStep);
    }

    let HirExprKind::Index(inner) = &outer.idx.kind else {
        return Err(Blocker::IndexIsNotAnArrayRead);
    };

    if !matches!(inner.receiver.kind, HirExprKind::Local(_)) {
        return Err(Blocker::IndexIsNotAnArrayRead);
    }

    if own.class_of(&inner.idx) != IndexClass::Affine {
        return Err(Blocker::IndexArrayNotReadInStep);
    }

    // Affine says the index *moves in step*. It does not say the expression can
    // be run again — and this pass emits it twice more.
    if !rematerialisable(&inner.idx) {
        return Err(Blocker::IndexWalkNotRematerialisable);
    }

    // Scalars only. A prefetch reads nothing and so touches no refcount, but an
    // owning element type means the receiver's own indexing carries teardown
    // decisions this pass has no reason to open — and the shape that pays is a
    // table of scalars, read through a table of integers.
    let elem = outer
        .receiver
        .ty
        .peel_indexable()
        .ok_or(Blocker::ElementTypeNotScalar)?;
    if !elem.is_value_primitive() {
        return Err(Blocker::ElementTypeNotScalar);
    }

    let index_elem = inner
        .receiver
        .ty
        .peel_indexable()
        .ok_or(Blocker::IndexElementNotInteger)?;
    if !index_elem.is_integer() {
        return Err(Blocker::IndexElementNotInteger);
    }

    // Both arrays are re-emitted at the top of the body, so both must be bound outside it.
    if declared_inside(&outer.receiver, body_locals)
        || declared_inside(&inner.receiver, body_locals)
    {
        return Err(Blocker::ReceiverDeclaredInsideTheLoop);
    }

    // The length each receiver carries, read off the stamp and nowhere else.
    // `Unknown` is a refusal: a table with no length has nothing to weigh
    // against the host's cache, and an index array with no length has no bound
    // to clamp the lookahead into.
    let base_len = established(outer.len_source).ok_or(Blocker::BufferLengthNotEstablished)?;
    let inner_len = established(inner.len_source).ok_or(Blocker::BufferLengthNotEstablished)?;

    Ok(Gather {
        base: (*outer.receiver).clone(),
        inner: (*inner.receiver).clone(),
        affine: (*inner.idx).clone(),
        base_len,
        inner_len,
        elem: elem.clone(),
        index_elem: index_elem.clone(),
    })
}

/// Whether `e` may be emitted a second and a third time.
///
/// This is not [`classify`]. That consumer only stamps a directive, so its default of
/// `Invariant` for unknown shapes merely loses a boost. Here the expression is re-emitted:
/// `clamped_lookahead` evaluates the index expression three times per iteration. An
/// unknown call or allocation would then run again, so the answer must be a closed
/// whitelist. Literals, unchangeable bindings and arithmetic over them pass. Everything
/// else is refused, loads and branching operators included.
///
/// Division passes: a re-emitted divide traps on the same operands, in the same iteration,
/// as the original. A trapping cast is refused, because the hint runs on the lookahead
/// index and could abort on a value the program never narrows.
fn rematerialisable(e: &HirExpr) -> bool {
    match &e.kind {
        // Leaves that read no memory the loop body could have written and call
        // nothing: a literal, the induction or another binding, the receiver.
        HirExprKind::IntLiteral(_)
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::SelfExpr => true,
        HirExprKind::Cast(c) => !c.kind.is_trapping() && rematerialisable(&c.expr),
        HirExprKind::Unary(u) => rematerialisable(&u.operand),
        HirExprKind::ArithBinary(b) => rematerialisable(&b.lhs) && rematerialisable(&b.rhs),
        HirExprKind::BitBinary(b) => rematerialisable(&b.lhs) && rematerialisable(&b.rhs),
        // The default is *refuse*, and it is the safe direction: an unmodelled
        // shape costs a hint, where admitting one costs whatever running it a
        // second time costs — up to a second allocation or a second store.
        _ => false,
    }
}

/// The length a receiver's stamp establishes, `None` when it establishes none.
///
/// Reads the stamp `hir_analyses::len_source` left on the access, and nothing else. A
/// second answer to "how long is this buffer" could disagree with the guard that weighs
/// it. A `new T[n]` binding is stamped `Const(n)` when the count is literal, which folds
/// the size test at compile time, and `Header` otherwise.
fn established(stamped: HirLenSource) -> Option<HirLenSource> {
    match stamped {
        HirLenSource::Const(n) => Some(HirLenSource::Const(n)),
        HirLenSource::Header => Some(HirLenSource::Header),
        HirLenSource::Unknown => None,
    }
}

/// Whether `receiver` names a local the loop body itself declares.
///
/// The hint sits at the head of the body and re-emits both receivers there, so
/// a receiver the body binds does not exist yet where the hint names it:
/// codegen has no slot for it, and a program that compiles at `-O0` would stop
/// compiling at `-O1`. `body_locals` is `HirBlock::bound_locals`.
fn declared_inside(receiver: &HirExpr, body_locals: &HashSet<LocalId>) -> bool {
    matches!(&receiver.kind, HirExprKind::Local(id) if body_locals.contains(id))
}
