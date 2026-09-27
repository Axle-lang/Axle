//! Statement-level idiom recognition: rewrite `for i of lo..hi`
//! loops whose body is a single `arr[i] = byte_const`,
//! `dst[i] = src[i]`, or `a[i + d] = a[i + s]` into
//! `HirStmtKind::ArrayFill` / `HirStmtKind::ArrayCopy` /
//! `HirStmtKind::ArrayMove` ([`array_move`]). Codegen lowers the new
//! variants to `@llvm.memset` / `@llvm.memcpy` / `@llvm.memmove`
//! directly.
//!
//! The matcher is a pure HIR walk and lives in sema rather than in
//! codegen so codegen stays a strict transcriber — it never inspects
//! loop body shape, it just lowers whichever variant sema produced.
//!
//! ## Interaction with `uninit_alloc`
//!
//! This pass runs in `run_pre_check`; `uninit_alloc` runs later in
//! `run_post_check`, and flips a zero-`ArrayRepeat` decl's `uninit_ok`
//! (skipping the calloc zero-fill) when it recognises a following
//! `for (i of 0..N) { dst[i] = … }` that writes every element. Once this
//! pass has canonicalised a fill loop into an `ArrayFill`, that statement
//! is no longer a `ForOf` and `uninit_alloc` cannot see it — so this pass
//! flips `uninit_ok` itself, in the same step, whenever the `ArrayFill` it
//! just emitted covers the whole buffer with a non-zero byte
//! ([`calloc_elision`]). Otherwise `let a = T[N]; for i { a[i] =
//! nonzero }` would `memset(0)` the buffer (the calloc) and then `memset`
//! it again — one wasted traversal.
//!
//! The two post-passes are complementary and never overlap: a **zero**
//! fill over a calloc is the dead write, and the `ArrayFill` is dropped; a
//! **non-zero** exhaustive fill is the live write, and the calloc is
//! dropped instead. `tests/samples/compile_pass/arrays/`
//! `s08_zero_alloc_then_full_fill.axle` locks the correctness of the
//! result either way.
//!
//! Soundness gates — every one must hold, and the direction is towards
//! declining: a loop left un-recognised runs element by element, while a bulk
//! op minted over a shape outside these gates is undefined behaviour.
//!
//!   * The body has no tail expression, and exactly one statement is an
//!     `Expression(Assign(...))` matching the idiom shape below. A body
//!     of exactly that one statement matches directly; a body carrying
//!     other statements alongside it is handled by fission (see below),
//!     under a narrower, additional set of gates.
//!   * The lvalue is `arr[i]` where `i` is the induction local.
//!   * The receiver type is pointer-like (`peel_indexable` succeeds),
//!     so it lowers to a single SSA buffer pointer at codegen time.
//!   * For fill: the RHS literal's storage bytes must all be the same
//!     (byte-replicable). The check here mirrors codegen's
//!     `try_extract_byte_from_hir`; codegen still re-asserts on the
//!     emit path as a defensive guard.
//!   * For copy: the RHS is `Index(other, i)` over a pointer-like
//!     receiver of the same element type, AND sema can prove `dst`
//!     and `src` denote **distinct, non-aliasing buffers** (each a
//!     bare local rooted at a different fresh allocation, neither
//!     reassigned — see [`alias`]). `@llvm.memcpy` is undefined
//!     behaviour on overlapping operands, and an array value is a
//!     pointer — so `let b = a; for i { b[i] = a[i] }` would memcpy a
//!     buffer onto itself. When distinctness is not provable the loop
//!     is left as a plain element copy (always correct). The
//!     same-SSA-buffer `arr[i] = arr[i]` case is additionally caught
//!     at codegen.
//!   * For a **same-array affine shift** — `a[i + d] = a[i + s]` over
//!     the SAME bare local, `d`/`s` compile-time integers — the loop
//!     rewrites to `HirStmtKind::ArrayMove` (`@llvm.memmove`) instead,
//!     but ONLY when `d < s`; see [`array_move`] for the direction
//!     proof (the opposite direction is a self-cascading write with no
//!     bulk-op equivalent, and is never rewritten).
//!
//! ## Multi-statement loop-body fission
//!
//! A body of exactly one statement reaches [`recognise::recognise_fill_or_copy`]
//! directly; a body carrying other, independent statements alongside the
//! idiom statement — `for i of 0..n { a[i] = 0; count = count + 1; }` —
//! goes through [`fission::try_peel`] instead, once the direct match
//! fails. `try_peel` locates the single statement matching the idiom
//! shape and checks every OTHER statement against a narrow whitelist: a
//! fresh `let` or a plain local assignment / compound-assignment /
//! increment, all built from `HirExpr::is_pure_arith_leaf` — no memory
//! read, no call, no allocation, no `if` / nested loop / `break` /
//! `continue` / `return` / `throw`. Two consequences fall out of that
//! whitelist by construction: an "other" statement can never observe or
//! corrupt the peeled buffer(s) (no memory read at all), and the
//! residual loop can never exit early (nothing in the whitelist can
//! call, branch, or propagate an exception) — so it always completes the
//! same `N` iterations the original loop would have, and the bulk op's
//! position relative to the residual loop is behaviourally irrelevant.
//! On success two statements replace the original loop: the peeled
//! `ArrayFill` / `ArrayCopy`, then a residual loop of the same kind and
//! range, body shrunk to the other statements. Ambiguous shapes (zero or
//! more than one candidate statement) are conservatively left as a plain
//! loop.

mod alias;
mod array_move;
mod calloc_elision;
mod fission;
mod for_loop;
mod recognise;

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{
    walk_block_rewrite, walk_hir_expr, walk_stmt_rewrite, HirStmtRewrite, HirVisit,
};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirForPattern, HirProgram, HirStmt, HirStmtKind, LocalId,
};
use axle_hir_facts::place::counts::trusted_buf_counts;

use alias::AliasMap;

pub(super) fn run(program: &mut HirProgram) {
    // Per-body alias map: aliasing is a body-local property, so a
    // fresh `AliasMap` is built for each function and each top-level
    // lambda before its block is rewritten.
    for f in &mut program.functions {
        // The matchers prove a range in range with these, so they are the
        // counts of the bindings this body never re-binds — never the raw
        // field, which still holds the declaring buffer's count until
        // `hir_analyses::buf_count` clears it, long after this transform.
        let buf_counts = trusted_buf_counts(&f.body, &f.locals);
        let mut p = ArrayIdioms {
            aliases: AliasMap::build(&f.body),
            buf_counts,
            decls: Vec::new(),
        };
        p.rewrite_block(&mut f.body);
    }
    // Lambdas carry no locals table here, so no `static_buf_count` is
    // reachable — with no proven buffer size every idiom candidate keeps
    // its guarded scalar loop, which is the memory-safe direction.
    for lambda in &mut program.lambdas {
        let mut p = ArrayIdioms {
            aliases: AliasMap::build(&lambda.body),
            buf_counts: HashMap::new(),
            decls: Vec::new(),
        };
        p.rewrite_block(&mut lambda.body);
    }
}

struct ArrayIdioms {
    aliases: AliasMap,
    buf_counts: HashMap<LocalId, u64>,
    /// The locals declared so far in each block being rewritten, innermost
    /// last.
    decls: Vec<HashSet<LocalId>>,
}

/// What the matchers know about the body being rewritten.
struct BodyFacts<'a> {
    /// Which array locals are provably distinct buffers.
    aliases: &'a AliasMap,
    /// The constant counts of the buffers the body never re-binds.
    buf_counts: &'a HashMap<LocalId, u64>,
    /// The locals declared earlier in the block the candidate loop sits in.
    earlier_decls: &'a HashSet<LocalId>,
}

#[cfg(test)]
impl<'a> BodyFacts<'a> {
    /// The facts a test hands a matcher directly.
    fn of(
        aliases: &'a AliasMap,
        buf_counts: &'a HashMap<LocalId, u64>,
        earlier_decls: &'a HashSet<LocalId>,
    ) -> Self {
        Self {
            aliases,
            buf_counts,
            earlier_decls,
        }
    }
}

impl HirStmtRewrite for ArrayIdioms {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        // Bottom-up: rewrite inner blocks first (via `rewrite_stmt`'s
        // descent below), then reconcile this block — a nested matchable
        // idiom collapses to ArrayFill / ArrayCopy before the outer
        // for-of (if any) is itself examined.
        self.decls.push(HashSet::new());
        walk_block_rewrite(self, block);
        self.decls.pop();
        // Reconcile each freshly-emitted `ArrayFill` with the allocation
        // right before it: one of the two writes is always redundant.
        calloc_elision::reconcile(block);
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // Descend into nested blocks first (the default walk), then try
        // the idiom match on the (possibly already-rewritten) statement.
        // A match can replace one statement with two — the peeled bulk
        // op plus a residual loop, see the fission section above — which
        // is exactly what `HirStmtRewrite` exists to let a pass do.
        let mut rebuilt = Vec::new();
        walk_stmt_rewrite(self, stmt, &mut rebuilt);
        let empty = HashSet::new();
        for s in rebuilt {
            let declared = if let HirStmtKind::VariableDecl(d) = &s.kind {
                Some(d.local)
            } else {
                None
            };
            let facts = BodyFacts {
                aliases: &self.aliases,
                buf_counts: &self.buf_counts,
                earlier_decls: self.decls.last().unwrap_or(&empty),
            };
            // Both loop forms normalise to the same `(LocalId,
            // HirRangeBinary)` couple before the shared body matcher runs,
            // so a C-style `for (i = lo; i < hi; i++)` fills / copies the
            // same way its `for i of lo..hi` twin does.
            match try_rewrite_for_of(&s, &facts)
                .or_else(|| for_loop::try_rewrite_for_loop(&s, &facts))
            {
                Some(replacement) => out.extend(replacement),
                None => out.push(s),
            }
            if let (Some(local), Some(frame)) = (declared, self.decls.last_mut()) {
                frame.insert(local);
            }
        }
    }
}

/// Returns `Some(replacement)` when `stmt` is a `for i of lo..hi { … }`
/// whose body matches the fill or copy shape (a single-statement
/// replacement) or a fissionable multi-statement body (a two-statement
/// replacement: the peeled bulk op, then a residual `for-of` over the
/// same range — see the module-level fission section). The copy shape
/// is additionally gated on a no-overlap proof via `aliases` —
/// `@llvm.memcpy` is UB when `dst` and `src` overlap.
fn try_rewrite_for_of(stmt: &HirStmt, facts: &BodyFacts<'_>) -> Option<Vec<HirStmt>> {
    let HirStmtKind::ForOf(for_of) = &stmt.kind else {
        return None;
    };
    let induction = match &for_of.pattern {
        HirForPattern::Identifier(id) => *id,
        // Destructuring patterns over a range are rejected by codegen;
        // they certainly don't match a single `arr[i] = …` body either.
        HirForPattern::Destructure(_) => return None,
    };
    let range = match &for_of.iterable.kind {
        HirExprKind::RangeBinary(r) => r,
        _ => return None,
    };
    if let Some(one) =
        recognise::recognise_fill_or_copy(induction, range, &for_of.body, stmt.span, facts)
    {
        return Some(vec![one]);
    }
    let (bulk, residual) = fission::try_peel(induction, range, &for_of.body, facts)?;
    let mut residual_for_of = for_of.clone();
    residual_for_of.body = residual;
    Some(vec![
        bulk,
        HirStmt::new(HirStmtKind::ForOf(residual_for_of), stmt.span),
    ])
}

/// `true` when `expr` reads `target` anywhere in its subtree. Rides
/// `HirVisit` so every variant is covered without re-rolling the descent.
/// Shared by [`for_loop`]'s bound-hoistability check and
/// [`recognise`]'s runtime-fill-byte admissibility check.
pub(super) fn references_local(expr: &HirExpr, target: LocalId) -> bool {
    struct Finder {
        target: LocalId,
        found: bool,
    }
    impl HirVisit for Finder {
        fn visit_expr(&mut self, e: &HirExpr) {
            if self.found {
                return;
            }
            if matches!(&e.kind, HirExprKind::Local(id) if *id == self.target) {
                self.found = true;
                return;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut f = Finder {
        target,
        found: false,
    };
    f.visit_expr(expr);
    f.found
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, BoundsCheckPolicy, FillByte, HirAllocStrategy, HirArrayFillStmt,
        HirAssignExpr, HirForOfStmt, HirLValue, HirLenSource, HirNodeId, HirRangeBinary, HirType,
        HirVariableDecl, IndexSignedness, RangeSignedness, ScalarSignedness,
    };

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A `LocalId → element-count` proof map covering every buffer local
    /// these tests use (0 and 3) over the `0..8` ranges they build, shaped
    /// like the one `axle_hir_facts::place::counts::trusted_buf_counts`
    /// builds.
    fn counts() -> HashMap<LocalId, u64> {
        [(0u32, 8u64), (3, 8)]
            .into_iter()
            .map(|(id, n)| (LocalId::new(id), n))
            .collect()
    }

    fn int_lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn local(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn arr_repeat(value: HirExpr, count: i128, uninit_ok: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::ArrayRepeat {
                value: Box::new(value),
                count: Box::new(int_lit(count)),
                uninit_ok,
                strategy: HirAllocStrategy::default(),
                fill_byte: None,
                headered: false,
            },
        )
    }

    fn decl_arr(local_id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local_id),
                name: format!("a{local_id}"),
                ty: HirType::HeapOwned(Box::new(HirType::I32)),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn zero_fill_stmt(dst_id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ArrayFill(HirArrayFillStmt {
                dst: local(dst_id, HirType::HeapOwned(Box::new(HirType::I32))),
                elem_ty: HirType::I32,
                range: HirRangeBinary {
                    inclusive: false,
                    lo: Box::new(int_lit(0)),
                    hi: Box::new(int_lit(8)),
                    signedness: RangeSignedness::default(),
                },
                value: int_lit(0),
                fill_byte: FillByte::Const(0),
            }),
            sp(),
        )
    }

    /// `let a = i32[8]; <ArrayFill a, 0>` — the calloc already zeroed the
    /// buffer, so the redundant zero-fill is removed.
    #[test]
    fn test_dead_zero_fill_after_calloc_is_removed() {
        let mut block = HirBlock::new(
            vec![
                decl_arr(0, arr_repeat(int_lit(0), 8, false)),
                zero_fill_stmt(0),
            ],
            sp(),
        );
        let mut p = ArrayIdioms {
            aliases: AliasMap::build(&block),
            buf_counts: HashMap::new(),
            decls: Vec::new(),
        };
        p.rewrite_block(&mut block);
        assert_eq!(
            block.stmts.len(),
            1,
            "the redundant zero-fill after a zero ArrayRepeat must be dropped"
        );
    }

    /// `let a = i32[8]` with `uninit_ok = true` is NOT calloc-zeroed —
    /// codegen `malloc`s it raw. Dropping the following `ArrayFill { 0 }`
    /// would expose uninitialised memory, so the peephole must NOT fire.
    /// This pins the order-independence guard (the peephole reads
    /// `uninit_ok`).
    #[test]
    fn test_zero_fill_after_uninit_alloc_is_kept() {
        let mut block = HirBlock::new(
            vec![
                decl_arr(0, arr_repeat(int_lit(0), 8, true)),
                zero_fill_stmt(0),
            ],
            sp(),
        );
        let mut p = ArrayIdioms {
            aliases: AliasMap::build(&block),
            buf_counts: HashMap::new(),
            decls: Vec::new(),
        };
        p.rewrite_block(&mut block);
        assert_eq!(
            block.stmts.len(),
            2,
            "an uninit_ok buffer is raw malloc — its zero-fill must be retained"
        );
    }

    fn store_index(dst_id: u32, idx_id: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(local(
                            dst_id,
                            HirType::HeapOwned(Box::new(HirType::I32)),
                        )),
                        idx: Box::new(local(idx_id, HirType::I64)),
                        idx_signedness: IndexSignedness::default(),
                        check: BoundsCheckPolicy::default(),
                        len_source: HirLenSource::Unknown,
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    fn fill_loop(idx_id: u32, count: i128, body_stmt: HirStmt) -> HirStmt {
        fill_loop_block(idx_id, count, HirBlock::new(vec![body_stmt], sp()))
    }

    /// Like [`fill_loop`] but wraps a full multi-statement body block,
    /// so the fission tests can exercise a loop body carrying the idiom
    /// statement alongside other independent statements.
    fn fill_loop_block(idx_id: u32, count: i128, body: HirBlock) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(idx_id)),
                iterable: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I64,
                    HirExprKind::RangeBinary(HirRangeBinary {
                        inclusive: false,
                        lo: Box::new(int_lit(0)),
                        hi: Box::new(int_lit(count)),
                        signedness: RangeSignedness::default(),
                    }),
                ),
                body,
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// `for i { a[i] = 0x01010101 }` over a byte-replicable literal (all
    /// four `i32` bytes equal) rewrites to an `ArrayFill` (memset happy
    /// path). A non-replicable literal (e.g. `7` = `07 00 00 00`) would
    /// NOT rewrite — `extract_fill_byte` returns `None`.
    #[test]
    fn test_literal_fill_loop_rewrites_to_array_fill() {
        let body = store_index(0, 1, int_lit(0x0101_0101));
        let stmt = fill_loop(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        let mut rewritten =
            try_rewrite_for_of(&stmt, &BodyFacts::of(&aliases, &counts(), &HashSet::new()))
                .expect("literal fill must rewrite");
        assert_eq!(rewritten.len(), 1, "single-statement body: one replacement");
        assert!(matches!(
            rewritten.remove(0).kind,
            HirStmtKind::ArrayFill(_)
        ));
    }

    /// `for i { a[i] = b[i] }` where `b` is the array `a` itself (same
    /// local) is NOT provably distinct — the copy must stay an
    /// element-wise loop (memcpy on overlapping operands is UB).
    #[test]
    fn test_self_copy_loop_is_not_rewritten() {
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Index(axle_hir::HirIndexExpr {
                receiver: Box::new(local(0, HirType::HeapOwned(Box::new(HirType::I32)))),
                idx: Box::new(local(1, HirType::I64)),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::default(),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        );
        let body = store_index(0, 1, rhs);
        let stmt = fill_loop(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(
            try_rewrite_for_of(&stmt, &BodyFacts::of(&aliases, &counts(), &HashSet::new()))
                .is_none(),
            "a copy of a buffer onto itself must not become a memcpy"
        );
    }

    /// `dst[idx] = value` over a `T[]` receiver of element type `elem`.
    fn store_index_elem(dst_id: u32, idx_id: u32, value: HirExpr, elem: HirType) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(local(dst_id, HirType::HeapOwned(Box::new(elem)))),
                        idx: Box::new(local(idx_id, HirType::I64)),
                        idx_signedness: IndexSignedness::default(),
                        check: BoundsCheckPolicy::default(),
                        len_source: HirLenSource::Unknown,
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    /// `for i { a[i] = b }` over an `i8` buffer with a loop-invariant
    /// runtime `b` rewrites to an `ArrayFill` whose byte is
    /// `FillByte::Runtime` — memset can carry a runtime byte for a
    /// single-byte element.
    #[test]
    fn test_runtime_byte_fill_over_i8_rewrites_to_runtime_fill() {
        let body = store_index_elem(0, 1, local(2, HirType::I8), HirType::I8);
        let stmt = fill_loop(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        let mut rewritten =
            try_rewrite_for_of(&stmt, &BodyFacts::of(&aliases, &counts(), &HashSet::new()))
                .expect("runtime i8 fill must rewrite");
        assert_eq!(rewritten.len(), 1, "single-statement body: one replacement");
        let HirStmtKind::ArrayFill(fill) = rewritten.remove(0).kind else {
            panic!("expected ArrayFill");
        };
        assert!(matches!(fill.fill_byte, FillByte::Runtime(_)));
    }

    /// `for i { a[i] = b }` over an `i32` buffer must NOT take the runtime
    /// memset path — a 4-byte element cannot be filled from one runtime
    /// byte (`storage_byte_size != 1`), so the loop is left alone.
    #[test]
    fn test_runtime_byte_fill_over_i32_is_rejected() {
        let body = store_index_elem(0, 1, local(2, HirType::I32), HirType::I32);
        let stmt = fill_loop(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(
            try_rewrite_for_of(&stmt, &BodyFacts::of(&aliases, &counts(), &HashSet::new()))
                .is_none(),
            "a non-byte-replicable runtime i32 fill must stay a loop"
        );
    }

    /// `for i { a[i] = i }` is not loop-invariant — the value reads the
    /// induction variable, so it varies per iteration and cannot be
    /// hoisted into a single memset byte.
    #[test]
    fn test_runtime_value_reading_induction_is_not_invariant() {
        let body = store_index_elem(0, 1, local(1, HirType::I8), HirType::I8);
        let stmt = fill_loop(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(
            try_rewrite_for_of(&stmt, &BodyFacts::of(&aliases, &counts(), &HashSet::new()))
                .is_none(),
            "a fill value that reads the induction var is not loop-invariant"
        );
    }

    /// A `FillByte::Runtime` fill following a `calloc` buffer must NOT be
    /// reconciled: the runtime byte is not provably zero (so the fill is
    /// not dead) and not provably non-zero (so the calloc is kept).
    #[test]
    fn test_runtime_fill_after_calloc_is_kept() {
        let i8_arr = HirType::HeapOwned(Box::new(HirType::I8));
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "a".into(),
                ty: i8_arr.clone(),
                init: Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    i8_arr.clone(),
                    HirExprKind::ArrayRepeat {
                        value: Box::new(int_lit(0)),
                        count: Box::new(int_lit(8)),
                        uninit_ok: false,
                        strategy: HirAllocStrategy::default(),
                        fill_byte: None,
                        headered: false,
                    },
                )),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let fill = HirStmt::new(
            HirStmtKind::ArrayFill(HirArrayFillStmt {
                dst: local(0, i8_arr),
                elem_ty: HirType::I8,
                range: HirRangeBinary {
                    inclusive: false,
                    lo: Box::new(int_lit(0)),
                    hi: Box::new(int_lit(8)),
                    signedness: RangeSignedness::default(),
                },
                value: local(2, HirType::I8),
                fill_byte: FillByte::Runtime(local(2, HirType::I8)),
            }),
            sp(),
        );
        let mut block = HirBlock::new(vec![decl, fill], sp());
        let mut p = ArrayIdioms {
            aliases: AliasMap::build(&block),
            buf_counts: HashMap::new(),
            decls: Vec::new(),
        };
        p.rewrite_block(&mut block);
        assert_eq!(
            block.stmts.len(),
            2,
            "a runtime-byte fill after a calloc must keep both the calloc and the fill"
        );
        // The calloc must not be flipped to a raw (uninit_ok) malloc.
        let HirStmtKind::VariableDecl(decl) = &block.stmts[0].kind else {
            panic!("expected the array decl to survive");
        };
        let Some(HirExprKind::ArrayRepeat { uninit_ok, .. }) = decl.init.as_ref().map(|e| &e.kind)
        else {
            panic!("expected an ArrayRepeat init");
        };
        assert!(
            !uninit_ok,
            "a not-provably-non-zero runtime fill must not flip the calloc to raw malloc"
        );
    }

    /// `count = count + 1` — a plain local update built from a pure
    /// arithmetic leaf — is fission-safe alongside an unrelated fill.
    fn counter_stmt(count_id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I32,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(count_id)),
                    value: Box::new(HirExpr::new(
                        HirNodeId::new(0),
                        sp(),
                        HirType::I32,
                        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
                            div: Default::default(),
                            signedness: ScalarSignedness::default(),
                            op: ArithOp::Add,
                            lhs: Box::new(local(count_id, HirType::I32)),
                            rhs: Box::new(int_lit(1)),
                            unified_ty: HirType::I32,
                            exactness: Default::default(),
                        }),
                    )),
                }),
            )),
            sp(),
        )
    }

    /// `for i { a[i] = 0; count = count + 1; }` — a fill idiom sharing
    /// its loop body with an independent counter update — fissions into
    /// the `ArrayFill` plus a residual `for-of` carrying only the
    /// counter update.
    #[test]
    fn test_multi_stmt_fill_with_independent_counter_fissions() {
        let body = HirBlock::new(vec![store_index(0, 1, int_lit(0)), counter_stmt(2)], sp());
        let stmt = fill_loop_block(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        let rewritten =
            try_rewrite_for_of(&stmt, &BodyFacts::of(&aliases, &counts(), &HashSet::new()))
                .expect("independent counter must fission");
        assert_eq!(rewritten.len(), 2, "peeled bulk op + residual loop");
        assert!(matches!(rewritten[0].kind, HirStmtKind::ArrayFill(_)));
        let HirStmtKind::ForOf(residual) = &rewritten[1].kind else {
            panic!("expected the residual loop to stay a for-of");
        };
        assert_eq!(
            residual.body.stmts.len(),
            1,
            "the fill statement is peeled out of the residual body"
        );
    }

    /// The counter statement is not fission-safe once it reassigns the
    /// buffer local itself (`arr = arr`, contrived but decidable): the
    /// idiom must stay a plain loop rather than peel a bulk op whose
    /// buffer the residual loop can still re-point.
    #[test]
    fn test_multi_stmt_fill_reassigning_buffer_is_not_fissioned() {
        let reassign_buffer = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(local(3, HirType::HeapOwned(Box::new(HirType::I32)))),
                }),
            )),
            sp(),
        );
        let body = HirBlock::new(vec![store_index(0, 1, int_lit(0)), reassign_buffer], sp());
        let stmt = fill_loop_block(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(
            try_rewrite_for_of(&stmt, &BodyFacts::of(&aliases, &counts(), &HashSet::new()))
                .is_none(),
            "an other-statement reassigning the buffer local must block fission"
        );
    }

    /// Two statements both matching the fill/copy assignment shape is
    /// ambiguous: fission conservatively declines rather than guess
    /// which one to peel.
    #[test]
    fn test_multi_stmt_two_fill_candidates_is_ambiguous_and_not_fissioned() {
        let body = HirBlock::new(
            vec![store_index(0, 1, int_lit(0)), store_index(3, 1, int_lit(0))],
            sp(),
        );
        let stmt = fill_loop_block(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(
            try_rewrite_for_of(&stmt, &BodyFacts::of(&aliases, &counts(), &HashSet::new()))
                .is_none(),
            "two idiom-shaped statements in one body must not be fissioned"
        );
    }

    /// The bounds of every bulk copy left in `function` after the full
    /// front end.
    fn copies_in(src: &str, function: &str) -> Vec<axle_hir::BulkBounds> {
        struct Copies(Vec<axle_hir::BulkBounds>);
        impl HirVisit for Copies {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                if let HirStmtKind::ArrayCopy(c) = &stmt.kind {
                    self.0.push(c.bounds);
                }
                axle_hir::visitor::walk_hir_stmt(self, stmt);
            }
        }
        let program = crate::tests::analyze_code(src).expect("the fixture compiles");
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture defines the function");
        let mut copies = Copies(Vec::new());
        copies.visit_block(&f.body);
        copies.0
    }

    /// A buffer's growth step — a fresh array, the prefix copied across, the
    /// array published — becomes one copy checked against both lengths.
    #[test]
    fn test_growth_copy_into_a_fresh_array_is_one_checked_copy() {
        let src = "fn grow(old : u8[], n : i32) : u8[] {
            let grown : u8[] = malloc<u8>(n * 2);
            for (i of 0..n) { grown[i] = old[i]; }
            return grown;
}
            fn main() : i32 { let a : u8[] = malloc<u8>(4); let b : u8[] = grow(a, 4); return b.length as i32; }
";
        let copies = copies_in(src, "grow");
        assert!(
            matches!(copies.as_slice(), [axle_hir::BulkBounds::Checked { .. }]),
            "one checked copy expected: {copies:?}"
        );
    }

    /// The fresh array is named as an argument before the copy: the callee
    /// saw that buffer, so nothing proves the source is not it.
    #[test]
    fn test_fresh_array_named_before_the_copy_keeps_the_loop() {
        let src = "fn peek(b : u8[]) : i32 { return b[0] as i32; }
            fn fill(old : u8[], n : i32) : i32 {
            let grown : u8[] = malloc<u8>(16);
            let first : i32 = peek(grown);
            for (i of 0..n) { grown[i] = old[i]; }
            return first + (grown[0] as i32);
}
            fn main() : i32 { let a : u8[] = malloc<u8>(4); return fill(a, 2); }
";
        assert!(copies_in(src, "fill").is_empty());
    }

    /// The fresh array is declared outside a loop around the copy: every
    /// round but the first copies into a buffer declared before it once, and
    /// "before the copy" no longer holds on every execution.
    #[test]
    fn test_fresh_array_declared_outside_an_enclosing_loop_keeps_the_loop() {
        let src = "fn twice(old : u8[], n : i32) : i32 {
            let grown : u8[] = malloc<u8>(16);
            for (r of 0..2) {
                for (i of 0..n) { grown[i] = old[i]; }
            }
            return grown[0] as i32;
}
            fn main() : i32 { let a : u8[] = malloc<u8>(4); return twice(a, 2); }
";
        assert!(copies_in(src, "twice").is_empty());
    }
}
