//! What the loop body's own declarations say about the buffers it names.
//!
//! Two questions, both answered from the body's statements rather than from a
//! type, and both about the same thing: the hint sits at the head of a loop body
//! and names two arrays, so it needs to know that each one exists there and how
//! long it is.
//!
//! - [`Buffers`] — the length a declaring `malloc<T>(…)` establishes, for the
//!   buffers whose type no longer carries one.
//! - [`declared_in`] — the locals the body itself binds, which the hint
//!   therefore may not name.
//!
//! Split from [`super::recognise`] because the shape of a gather and the
//! provenance of its buffers are different questions: one reads an expression
//! tree, the other the statements around it.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLenSource, HirStmt, HirStmtKind};

use crate::hir_shared::local_writes::written_locals;

/// The locals in one function body that name a header-carrying heap buffer.
///
/// # Why this exists next to `hir_analyses::len_source`
///
/// A receiver whose type already says `T[]` arrives stamped
/// [`HirLenSource::Header`] and needs nothing from here. This is the fallback
/// for one that does not: an access built without the type-driven stamp reaches
/// the pass with **no length at all**, and `len_source` — which runs later, and
/// completes the stamp from [`axle_hir::HirLocal::static_buf_count`] — has no
/// count to complete it from when the count is not a literal, which is exactly
/// the table big enough for a prefetch to pay.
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
    declared: HashMap<u32, HirLenSource>,
}

impl Buffers {
    /// The locals of `body` that a `malloc<T>(…)` declaration allocated and
    /// nothing re-binds, each with the length its declaration establishes.
    pub(super) fn of(body: &HirBlock) -> Self {
        let mut scan = DeclScan(HashMap::new());
        walk_hir_block(&mut scan, body);
        let rebound = written_locals(body);
        scan.0.retain(|id, _| !rebound.contains(id));
        Buffers { declared: scan.0 }
    }

    /// The length source to stamp on a minted access over `receiver`, given the
    /// stamp the real access carries. `None` when no length can be established,
    /// which is a refusal.
    pub(super) fn len_of(&self, receiver: &HirExpr, stamped: HirLenSource) -> Option<HirLenSource> {
        match stamped {
            HirLenSource::Const(n) => Some(HirLenSource::Const(n)),
            HirLenSource::Header => Some(HirLenSource::Header),
            HirLenSource::Unknown => match &receiver.kind {
                HirExprKind::Local(id) => self.declared.get(&id.0).copied(),
                _ => None,
            },
        }
    }
}

/// Collects the locals declared by a `malloc<T>(…)` initialiser, with the
/// length that declaration establishes.
///
/// A literal count answers `Const(n)` and not `Header`, deliberately: the two
/// describe the same buffer, the constant is the more precise description, and
/// it folds the whole size test at compile time where the header form pays a
/// load. It is also the answer `HirLocal::static_buf_count` carries for the same
/// site, so the length the guard weighs and the one the GEP shape is picked from
/// cannot come out different.
struct DeclScan(HashMap<u32, HirLenSource>);

impl HirVisit for DeclScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                if let HirExprKind::MallocArray(m) = &init.kind {
                    let len = match m.count.as_int_literal() {
                        Some(n) if n >= 0 => HirLenSource::Const(n as u64),
                        _ => HirLenSource::Header,
                    };
                    self.0.insert(decl.local.0, len);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Every local `body` declares, at any depth.
///
/// # Why the hint needs this
///
/// `hint_loop` inserts the hint at `body.stmts[0]`, and the hint re-emits the
/// table and the index array by name. `find` walks the whole body, so it will
/// happily recognise a gather over a buffer the body allocates per iteration —
/// and the hint would then read that name one statement *above* its own
/// declaration.
///
/// The failure is not subtle and it is not a mis-optimisation: codegen has no
/// binding for the local at that point and answers a typed internal error, so a
/// program that compiles at `-O0` stops compiling at `-O1`. Had the addressing
/// happened to resolve, the size test's header load (`ptr - 8` through an
/// uninitialised slot) would have been the next thing to go wrong.
pub(super) fn declared_in(body: &HirBlock) -> HashSet<u32> {
    let mut scan = DeclaredScan(HashSet::new());
    walk_hir_block(&mut scan, body);
    scan.0
}

struct DeclaredScan(HashSet<u32>);

impl HirVisit for DeclaredScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                self.0.insert(decl.local.0);
            }
            // A binder too, and recorded even though `Scan` does not descend
            // into a nested loop today. Resting this gate on that restriction
            // would make it a gate about `Scan` rather than about scope — and
            // the day `for (row of matrix)` binds an array, a name bound here
            // is a name the hint could read above its own binding.
            HirStmtKind::ForOf(fo) => match &fo.pattern {
                axle_hir::HirForPattern::Identifier(id) => {
                    self.0.insert(id.0);
                }
                axle_hir::HirForPattern::Destructure(ids) => {
                    self.0.extend(ids.iter().map(|id| id.0));
                }
            },
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Whether `receiver` names a local the loop body itself declares.
pub(super) fn declared_inside(receiver: &HirExpr, body_locals: &HashSet<u32>) -> bool {
    matches!(&receiver.kind, HirExprKind::Local(id) if body_locals.contains(&id.0))
}
