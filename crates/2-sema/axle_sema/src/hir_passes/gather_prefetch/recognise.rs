//! Which indexed reads are a gather this pass can look ahead of.
//!
//! Every clause answers *no* by default: a shape not positively recognised is
//! left alone, which costs a hint and nothing else.

use std::collections::HashSet;

use axle_hir::decision::Blocker;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLenSource, HirStmt, HirStmtKind, HirType, LocalId,
};

use crate::hir_analyses::loop_unroll::scatter_index::{classify, IndexClass};
use crate::hir_shared::local_writes::written_locals;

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
}

/// The locals in one function body that name a header-carrying heap buffer.
///
/// # Why this exists next to `hir_analyses::len_source`
///
/// A table big enough for a prefetch to pay is a table whose count is not a
/// literal, and such a buffer reaches this pass with **no length stamped at
/// all**: by the time an index node is built its receiver types as
/// `HeapOwned<T>` rather than `T[]`, which
/// [`crate::hir_builder::bounds::len_source_of`] answers `Unknown` for, and
/// `len_source` — which runs later, and completes the stamp from
/// [`axle_hir::HirLocal::static_buf_count`] — has no count to complete it from.
///
/// So the length is recovered here, from the declaring initialiser, and the
/// recovery is deliberately narrower than `len_source`'s: it is **not** a second
/// opinion about bounds. Nothing here can remove a guard or widen one — the only
/// thing this decides is whether a hint fires, and the refusal is "no hint".
///
/// # The premise, and where it is kept
///
/// `malloc<T>(count)` always carries the `[capacity | length]` header:
/// [`crate::hir_analyses::alloc_routing::strategy::decide_malloc_array`] routes
/// it to `LibcMalloc` or `HugeAlloc` and to nothing else, and both tiers
/// allocate `payload + ARRAY_HEADER_SIZE`. A stack or arena tier reachable from
/// that site is what would break this: the header read would then be the eight
/// bytes below a frame slot. `len_source`'s own downgrade rests on the same
/// sentence, which is why it is worth stating twice rather than assuming once.
///
/// A local the body **re-binds** is excluded. The count and the header belong to
/// the buffer the declaration allocated, and a re-binding may hand the name a
/// pointer that has neither.
pub(super) struct Buffers {
    headered: HashSet<u32>,
}

impl Buffers {
    /// The locals of `body` that a `malloc<T>(…)` declaration allocated and
    /// nothing re-binds.
    pub(super) fn of(body: &HirBlock) -> Self {
        let mut scan = DeclScan(HashSet::new());
        walk_hir_block(&mut scan, body);
        let rebound = written_locals(body);
        Buffers {
            headered: scan.0.difference(&rebound).copied().collect(),
        }
    }

    /// The length source to stamp on a minted access over `receiver`, given the
    /// stamp the real access carries. `None` when no length can be established,
    /// which is a refusal.
    fn len_of(&self, receiver: &HirExpr, stamped: HirLenSource) -> Option<HirLenSource> {
        match stamped {
            HirLenSource::Const(n) => Some(HirLenSource::Const(n)),
            HirLenSource::Header => Some(HirLenSource::Header),
            HirLenSource::Unknown => match &receiver.kind {
                HirExprKind::Local(id) if self.headered.contains(&id.0) => {
                    Some(HirLenSource::Header)
                }
                _ => None,
            },
        }
    }
}

/// Collects the locals declared by a `malloc<T>(…)` initialiser.
struct DeclScan(HashSet<u32>);

impl HirVisit for DeclScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                if matches!(init.kind, HirExprKind::MallocArray(_)) {
                    self.0.insert(decl.local.0);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The first gather in `body`, in the order the walk reaches it.
///
/// One per loop. A second over the same table would ask for a line the first
/// already requested, and one over a different table would double the hint
/// traffic for a win nothing has measured.
/// A refusal names the premise the **first candidate** was missing, because
/// that is the read the author most likely meant. A body with no candidate at
/// all is a different answer from one whose candidate fell a premise short, and
/// the two send a reader to different places.
pub(super) fn find(body: &HirBlock, induction: LocalId, bufs: &Buffers) -> Result<Gather, Blocker> {
    let mut scan = Scan {
        induction,
        bufs,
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

struct Scan<'a> {
    induction: LocalId,
    bufs: &'a Buffers,
    found: Option<Gather>,
    refused: Option<Blocker>,
}

impl HirVisit for Scan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found.is_none() {
            match gather_at(expr, self.induction, self.bufs) {
                Some(Ok(g)) => self.found = Some(g),
                Some(Err(b)) => self.refused = self.refused.or(Some(b)),
                None => {}
            }
        }
        walk_hir_expr(self, expr);
    }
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
    bufs: &Buffers,
) -> Option<Result<Gather, Blocker>> {
    let HirExprKind::Index(outer) = &expr.kind else {
        return None;
    };
    // Both arrays are named by a bare local, because each is emitted a second
    // time: an expression would be re-evaluated, and may not answer twice.
    if !matches!(outer.receiver.kind, HirExprKind::Local(_)) {
        return None;
    }
    Some(qualify(outer, induction, bufs))
}

/// The premises a candidate read must supply, in the order a reader would ask
/// them. The first one missing is the answer.
fn qualify(
    outer: &axle_hir::HirIndexExpr,
    induction: LocalId,
    bufs: &Buffers,
) -> Result<Gather, Blocker> {
    // Scattered — an affine walk is already prefetched by the hardware, so the
    // instruction would cost without buying anything back.
    if classify(&outer.idx, induction) != IndexClass::Scattered {
        return Err(Blocker::AccessAlreadyWalksInStep);
    }

    let HirExprKind::Index(inner) = &outer.idx.kind else {
        return Err(Blocker::IndexIsNotAnArrayRead);
    };
    if !matches!(inner.receiver.kind, HirExprKind::Local(_)) {
        return Err(Blocker::IndexIsNotAnArrayRead);
    }
    if classify(&inner.idx, induction) != IndexClass::Affine {
        return Err(Blocker::IndexArrayNotReadInStep);
    }

    // Scalars only. A prefetch reads nothing and so touches no refcount, but an
    // owning element type means the receiver's own indexing carries teardown
    // decisions this pass has no reason to open — and the measured shape is a
    // table of scalars, read through a table of integers.
    let elem = outer
        .receiver
        .ty
        .peel_indexable()
        .ok_or(Blocker::ElementTypeNotScalar)?;
    if !is_scalar(elem) {
        return Err(Blocker::ElementTypeNotScalar);
    }
    let index_elem = inner
        .receiver
        .ty
        .peel_indexable()
        .ok_or(Blocker::IndexElementNotInteger)?;
    if !is_integer(index_elem) {
        return Err(Blocker::IndexElementNotInteger);
    }

    // A table whose length nothing can establish has nothing to weigh against
    // the host's cache, and an index array whose length nothing can establish
    // has no bound to clamp the lookahead into. Both are refusals rather than
    // fallbacks: the fallback in each case is a header load from a buffer that
    // may not carry one.
    let base_len = bufs
        .len_of(&outer.receiver, outer.len_source)
        .ok_or(Blocker::BufferLengthNotEstablished)?;
    let inner_len = bufs
        .len_of(&inner.receiver, inner.len_source)
        .ok_or(Blocker::BufferLengthNotEstablished)?;

    Ok(Gather {
        base: (*outer.receiver).clone(),
        inner: (*inner.receiver).clone(),
        affine: (*inner.idx).clone(),
        base_len,
        inner_len,
    })
}

/// A plain copy with no owner — nothing a prefetch could disturb.
fn is_scalar(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
    )
}

/// The index array holds indices, so its elements are integers.
fn is_integer(ty: &HirType) -> bool {
    matches!(ty, HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64)
}
