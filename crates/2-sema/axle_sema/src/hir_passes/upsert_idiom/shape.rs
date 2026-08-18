//! Whether a container's three addressed methods have the shape the rewrite
//! calls them with.
//!
//! A role says *which* method plays a part. It says nothing about that method's
//! signature, and the rewrite does not ask — it emits `probe(recv, key)`,
//! `slot_read(recv, slot, default)` and `slot_write(recv, slot, value)` because
//! that is the shape it was written against. Those three calls are **synthesised**
//! here, so nothing has type-checked them; `lookup` and `insert` are the user's
//! own calls, already checked where they were written.
//!
//! Two things go wrong when the assumption is unstated:
//!
//! | Declared | Emitted | Result without this check |
//! |---|---|---|
//! | `store(self, slot)` | three arguments | `Incorrect number of arguments passed to called function!` — LLVM verification, no span, at the end of the build |
//! | `store(self, value, slot)` | `(recv, slot, value)` | the two are bound the wrong way round; with `V = i64` the types agree and the program silently computes the wrong answer |
//!
//! Both are refusals rather than diagnostics: a container the rewrite cannot
//! call is left alone, exactly like one that declared nothing, and the source
//! keeps its two probes.
//!
//! # Which parameter holds the slot
//!
//! Arity and types settle the first row. They cannot settle the second — a map
//! from `i64` to `i64` has the same two types either way round — and no name is
//! read here, by design. So the answer comes from the body: the slot is the
//! parameter the method **indexes with**. A `slot_read` / `slot_write` may use
//! parameter 1 in an index position and no other, and must use it at least once.
//! `self.values[slot] = value` says which one `slot` is without being asked.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{
    FunctionId, HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram, HirType, MapUpsertOps,
    MethodId, ParamId,
};

/// The parameter the slot is passed in — position 0 is the receiver.
const SLOT_PARAM: u32 = 1;

/// Whether the rewrite can call this container's methods as it emits them.
pub(super) fn is_callable(
    program: &HirProgram,
    methods: &[FunctionId],
    ops: &MapUpsertOps,
) -> bool {
    let of = |slot: MethodId| {
        methods
            .get(slot.0 as usize)
            .and_then(|fid| program.functions.get(fid.0 as usize))
    };
    let (Some(probe), Some(read), Some(write), Some(lookup)) = (
        of(ops.locate),
        of(ops.value_at),
        of(ops.set_value_at),
        of(ops.lookup),
    ) else {
        return false;
    };

    // The key and value types the rewrite will hand these methods come from the
    // user's own `lookup` call, so they are named relative to it rather than
    // guessed: whatever `lookup` takes and answers is what the three must accept.
    let (Some(key_ty), Some(value_ty)) = (param_ty(lookup, 1), Some(&lookup.return_type)) else {
        return false;
    };

    arity(probe, 2)
        && arity(read, 3)
        && arity(write, 3)
        && probe.return_type == HirType::I64
        && param_ty(probe, 1) == Some(key_ty)
        && param_ty(read, SLOT_PARAM) == Some(&HirType::I64)
        && param_ty(read, 2) == Some(value_ty)
        && read.return_type == *value_ty
        && param_ty(write, SLOT_PARAM) == Some(&HirType::I64)
        && param_ty(write, 2) == Some(value_ty)
        && write.return_type == HirType::Unit
        && indexes_with_the_slot_only(read)
        && indexes_with_the_slot_only(write)
}

/// Whether `f` takes exactly `n` parameters, receiver included.
fn arity(f: &HirFunction, n: usize) -> bool {
    f.params.len() == n
}

/// The declared type of `f`'s parameter at `at`.
fn param_ty(f: &HirFunction, at: u32) -> Option<&HirType> {
    f.params.get(at as usize).map(|p| &p.ty)
}

/// Whether every index in `f`'s body that names a parameter names the slot one,
/// and at least one does.
///
/// The second half is what makes it a recognition rather than a formality: a
/// body that indexes with no parameter at all has not shown where its slot goes,
/// so nothing here knows the rewrite would hand it over correctly.
fn indexes_with_the_slot_only(f: &HirFunction) -> bool {
    let mut scan = IndexParams {
        uses_slot: false,
        uses_other: false,
    };
    walk_hir_block(&mut scan, &f.body);
    scan.uses_slot && !scan.uses_other
}

/// Records which parameters appear in an index position.
struct IndexParams {
    uses_slot: bool,
    uses_other: bool,
}

impl IndexParams {
    /// Note every parameter `idx` reads. An index built out of the slot
    /// (`slot + 1`) still names it, and one built out of another parameter still
    /// names that one, so the walk answers for a computed index as well.
    fn note(&mut self, idx: &HirExpr) {
        let mut named = Params { seen: Vec::new() };
        named.visit_expr(idx);
        for id in named.seen {
            if id.0 == SLOT_PARAM {
                self.uses_slot = true;
            } else {
                self.uses_other = true;
            }
        }
    }

    /// The index of a write target, when the target is an element.
    fn note_target(&mut self, target: &HirLValue) {
        if let HirLValue::Index { idx, .. } = target {
            self.note(idx);
        }
    }
}

impl HirVisit for IndexParams {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Index(i) => self.note(&i.idx),
            HirExprKind::Assign(a) => self.note_target(&a.target),
            HirExprKind::Compound(c) => self.note_target(&c.target),
            HirExprKind::IncDec(i) => self.note_target(&i.target),
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// The parameters one expression reads.
struct Params {
    seen: Vec<ParamId>,
}

impl HirVisit for Params {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Param(id) = &expr.kind {
            self.seen.push(*id);
        }
        walk_hir_expr(self, expr);
    }
}
