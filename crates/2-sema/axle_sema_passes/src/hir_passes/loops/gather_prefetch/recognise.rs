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
    /// The rewrite re-stamps it on the node it mints, because that is the fact
    /// codegen's size test reads: it weighs `len × sizeof(elem)` against the
    /// host's last-level cache, and a length it had to re-derive from the
    /// receiver would be codegen deciding a shape (CONV-001). The same receiver
    /// is the same buffer, so the real access's stamp is the truth about it.
    pub(super) base_len: HirLenSource,
    /// Where the index array's element count comes from, likewise copied.
    ///
    /// The lookahead clamp reads `len(index)`, and an unstamped length is not
    /// a missing refinement there: codegen falls back to a header load, which
    /// on a static array reads the eight bytes *below* the buffer.
    pub(super) inner_len: HirLenSource,
    /// The table's element type, and the index array's.
    ///
    /// Carried rather than re-peeled at the two mint sites. Both are peeled
    /// *here*, where the scalar and integer clauses refuse a receiver that has
    /// no element type at all — so re-peeling downstream would be asking a
    /// question already answered, and would need a default for an answer that
    /// cannot arrive. There is no defensible default: the table's element width
    /// is what the size test scales the length by and what the address strides
    /// on, so a wrong one is a wrong verdict and a wrong address, silently.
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
    /// Descend only through the statements the body runs on its **own** path.
    ///
    /// The hint is placed at `body.stmts[0]`, so a gather the body reaches only
    /// under a branch — inside an `if`, a `try`, a `defer`, a nested loop — is a
    /// gather whose index expression the hint would evaluate on iterations the
    /// program never evaluates it on. That is not a wasted instruction, it is a
    /// different program: `if (d != 0) { table[index[j / d]] }` divides by zero
    /// from the head of the body, and a `let` inside the branch is not even in
    /// scope there.
    ///
    /// Straight-line statements only, listed rather than defaulted: a statement
    /// kind this does not name is not descended into, so a new one costs a hint
    /// rather than silently widening what the hint may re-evaluate.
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
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Closure(_)
    )
}

/// The gather `expr` is, if it is one.
///
/// The shape is `table[index[j]]` with `j` affine in the loop's induction
/// variable, and each half matters for a different reason. The outer index is
/// **scattered**, which is what makes the load unpredictable and therefore
/// worth anticipating. The inner index is **affine**, which is what makes
/// anticipating it possible: the value at `j + D` is reachable by shifting an
/// expression this pass can re-materialise, where a scattered inner index would
/// have to be run forward to be known.
///
/// `table[v]` for a plain non-induction local is scattered too, and is refused
/// for exactly that reason — there is no `v` at `j + D` to read.
/// `None` when `expr` is not even a candidate — anything that is not an element
/// read through a plain local naming the array. That distinction is what keeps
/// the journal readable: a body full of arithmetic would otherwise file one
/// refusal per expression, and the answer to "why did this loop get no hint"
/// would arrive buried under every node that never asked the question.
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

    // A table or index array whose length nothing can establish is refused, not
    // fallen back on: the fallback is a header load from a buffer that may not
    // carry one, and there is no bound to clamp the lookahead into. Both arrays
    // are re-emitted at the body top, so both must be in scope there
    // (`HirBlock::bound_locals`).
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

/// Whether `e` may be **emitted a second and a third time**.
///
/// # Why this is not the same question `classify` answers
///
/// [`classify`] was written for `random_access`, which reads a verdict and
/// stamps an unroll directive. Nothing there re-emits the expression, so its
/// bias — "anything unrecognised is `Invariant`", and an argument-less call or a
/// field read likewise — is the benign direction *for that consumer*: a lost
/// boost.
///
/// This pass re-emits. `clamped_lookahead` materialises the index expression
/// once inside the shifted value and once more inside the comparison that
/// clamps it, so a recognised gather evaluates it **three times per iteration**
/// counting the real access. Read as a licence to duplicate, `Invariant` stops
/// being benign: `table[index[bump(j)]]` classifies affine (a call folds over
/// its arguments), and the hint would call `bump` twice more per iteration. An
/// assignment or an allocation in that position reads as `Invariant` through the
/// catch-all arm and would be duplicated outright.
///
/// So the question is asked separately, as a closed whitelist of shapes that are
/// pure, cheap and answer the same thing twice: literals, the bindings a loop
/// body cannot change under it, and arithmetic over them. **Everything else is
/// refused**, including loads (`Index` / `Field`) and the branching operators —
/// a load is pure but doubles memory traffic for a hint, and refusing costs at
/// most a hint on an unproven shape.
///
/// Division is admitted: a re-emitted divide traps on exactly the operands the
/// original would, in the same iteration and before it, so the trap a program
/// was going to take is the trap it takes.
///
/// A **trapping cast** ([`axle_hir_core::ops::CastKind::is_trapping`]) is not, and the
/// division argument is exactly what excludes it: the hint runs against the
/// *lookahead* index, not the operand the body reaches, so a
/// `narrowChecked<T>` inside a rematerialised index aborts on a value the
/// source program never narrows. The two shapes are the same question with
/// opposite answers because one is re-run on the same operands and the other
/// is not.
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
/// One reading, from the stamp `hir_analyses::len_source` left on the access.
/// A `new T[n]` binding is typed `T[]`, so its index receiver is stamped
/// `Header` — or `Const(n)` when the count is literal, which is the more
/// precise description of the same buffer and folds the size test at compile
/// time. Nothing recovers a length the stamp does not carry: a second answer to
/// "how long is this buffer" is a second chance to disagree with the guard that
/// weighs it.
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
