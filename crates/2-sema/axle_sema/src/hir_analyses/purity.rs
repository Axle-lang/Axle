//! Per-function purity / memory-effect classification.
//!
//! Targets `memory(...)` LLVM attributes, `nofree`, `nosync`.
//! Populates [`HirProgram::purity`] with a [`PurityInfo`] per
//! function that codegen can consume to attach the matching
//! attribute.
//!
//! ## Classification rule
//!
//! A flat body (variable declarations + expression statements +
//! `Return`) over a whitelist of effect-free expression shapes maps to
//! one of three refined effects; anything else is `Unknown` (the
//! conservative attribute LLVM treats as full r/w):
//!
//! - `MemoryEffect::None` — the body is built exclusively from
//!   arithmetic / bit / cmp / unary operations over locals + params +
//!   literals + `self`, and scalar global uses, which materialise the
//!   constant sema stamped on the `HirGlobal` rather than loading storage.
//!   No memory is touched (`memory(none)`).
//! - `MemoryEffect::ArgMemRead` — the body additionally reads memory
//!   but every access is reached through the function's own pointer
//!   parameters (`self` included): `p.field`, `p[i]`, `*p`, and
//!   projections thereof (`memory(argmem: read)`).
//! - `MemoryEffect::ReadOnly` — the body reads memory but at least one
//!   access is rooted outside the parameter set (a local pointer that
//!   could alias a global / capture, a string literal); it still never
//!   writes, calls, allocates, or throws (`memory(read)`).
//!
//! Anything that assigns, calls, indexes for write, allocates, throws,
//! or branches via `if`/loop/`switch`/`try`/`defer` falls back to
//! `Unknown`. The refined effects ride
//! [`HirExpr::is_pure_arith_leaf`] / [`HirExpr::is_read_only_expr`] /
//! [`HirExpr::is_arg_mem_read_expr`], which are sound
//! over-approximations: a body classified `None` / `ArgMemRead` /
//! `ReadOnly` provably performs no more than the named effect.
//!
//! A value-position `if` (`HirExprKind::Ternary`) is on neither predicate's
//! whitelist, so [`PurityWalker::visit_expr`] visits its condition and branches
//! itself and keeps the coarsest effect, as [`PurityWalker::visit_block`] does
//! over statements. Only a top-level ternary is unwound: one nested as an
//! operand still reaches [`HirExpr::is_pure_arith_leaf`] and is `Unknown`, as
//! is a `match`.
//!
//! `no_free` / `no_sync` are claimed only for a body with **no observed
//! side effect at all**. Every freeing operation (`Free`, and the
//! drop-insertion `Drop*` / `Free*` statements) and every synchronising
//! operation (`Synchronized`, and an atomic `Refcount{Inc,Dec}` expression)
//! sets `observed_side_effect`, so gating on it keeps the pass from claiming
//! `nofree` on a field-freeing destructor (a use-after-free the optimiser
//! would be free to introduce) or `nosync` on a thread-shared atomic refcount
//! (a racy reorder). A side-effecting body simply loses the two flags — the
//! memory-safe direction. (The broader call-graph `nofree` — a function whose
//! transitive callees never free — is a separate stamp raised by
//! [`super::nofree`]; this pass owns only the strict body-local classification.)
//!
//! ## Native whitelist
//!
//! A **native** (`@link(symbol = …)` / runtime) declaration has no analysable body,
//! so `classify_function` cannot classify it. [`native_purity`] is the
//! per-symbol whitelist that vouches for the ones whose foreign effect IS
//! known, and it holds exactly one family: the faithful, errno-free libm ops
//! the compiler already lowers to a pure `@llvm.<op>.f64` intrinsic
//! (`memory(none)`). The runtime symbols are the codegen-side catalogue's
//! (`runtime_attrs`) and are deliberately absent here — a declaration stamped
//! from two catalogues is a drift channel with no diagnostic.
//!
//! It is **conservative** — a symbol absent from the whitelist gets no entry,
//! so codegen leaves it with just the `nounwind` every native carries. An
//! attribute that over-states a foreign body's purity is a miscompile the
//! verifier cannot catch, so a symbol is whitelisted only when its effect is
//! provably no more than the claim, and every transcendental that may set
//! `errno` stays out.
//!
//! [`HirExpr::is_pure_arith_leaf`]: axle_hir::HirExpr::is_pure_arith_leaf
//! [`HirExpr::is_read_only_expr`]: axle_hir::HirExpr::is_read_only_expr
//! [`HirExpr::is_arg_mem_read_expr`]: axle_hir::HirExpr::is_arg_mem_read_expr

use std::collections::HashMap;

use axle_common::abi::libm_symbol;
use axle_hir::analysis::{MemoryEffect, PurityInfo};
use axle_hir::{
    FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind,
};

use super::purity_compose::{self, Stripped};

/// Classify every function body and stamp [`HirProgram::purity`].
///
/// The **first** of the table's two write windows, and the only one that
/// installs a whole summary; [`raise_no_free`] is the second, and it moves one
/// field. Both are reached from this module, so "who writes the purity table"
/// has one answer and one file.
///
/// A function whose classification *is* [`PurityInfo::default`] gets no entry
/// at all — storing the conservative answer and storing nothing are the same
/// answer, and the map is keyed over every function in the program. That is why
/// the table's contract is **per field, never per entry**: a reader asks
/// `memory_effect`, or `no_free`, and treats an absent key exactly as it treats
/// the field's default. Reading the *presence* of an entry as "something was
/// proven here" would be wrong in both directions — a proven-default function
/// has none, and [`raise_no_free`] mints one for a function this pass declined
/// to classify.
pub(crate) fn run(program: &mut HirProgram) {
    // A native FFI declaration has no analysable body; only the per-symbol
    // whitelist can vouch for its effects.
    let mut table: HashMap<FunctionId, PurityInfo> = program
        .functions
        .iter()
        .filter(|f| f.is_native)
        .filter_map(|f| Some((f.id, native_purity(f)?)))
        .collect();
    // A body's summary reads its direct callees' (`purity_compose`), so the
    // table is iterated to its fixed point. It starts from "nothing is known"
    // and each round can only improve an entry, so it stops; the bound is the
    // longest call chain, which the function count caps.
    for _ in 0..=program.functions.len() {
        let mut changed = false;
        for f in program.functions.iter().filter(|f| !f.is_native) {
            let info = classify_function(f, &table);
            if info != PurityInfo::default() && table.get(&f.id) != Some(&info) {
                table.insert(f.id, info);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    program.purity.extend(table);
}

/// Raise `no_free` on each of `proven`, leaving every other field as it stands.
///
/// The purity table's second write window, opened for the interprocedural
/// [`super::nofree`] pass and closed again here: that pass computes which
/// functions are proven free-free across the call graph, and hands the answer
/// to the module that owns the table rather than reaching into it. One writer
/// per field, one file per table.
///
/// It only ever raises. A function [`run`] classified keeps its
/// `memory_effect`; one it declined to classify gains an entry whose other
/// fields are the conservative default, which is the answer an absent key
/// already carried. So the two windows compose in either evaluation order, and
/// a skipped [`super::nofree`] leaves the strict body-local classification
/// untouched — which is what lets its schedule row be optional.
pub(super) fn raise_no_free(
    program: &mut HirProgram,
    proven: impl IntoIterator<Item = FunctionId>,
) {
    for id in proven {
        program.purity.entry(id).or_default().no_free = true;
    }
}

/// Per-symbol purity whitelist for a **native** declaration, keyed on its
/// linked C / runtime symbol (`@link(symbol = …)`, else the bare name). Returns
/// `None` — the conservative default (codegen stamps only `nounwind`) — for
/// every symbol not proven pure here.
///
/// Each entry is justified individually; the direction is strict because an
/// over-claim on a foreign body miscompiles silently:
///
/// - Faithful libm ops (`sqrt` / `fabs` / `floor` / `ceil` / `trunc`) →
///   `memory(none)`. These are exactly the symbols the compiler already
///   lowers to the pure `@llvm.<op>.f64` intrinsic
///   ([`axle_hir::IntrinsicLowering::for_link_name`]); the intrinsic form is
///   `memory(none)` and errno-free, so the native declaration carries the
///   same summary consistently. The transcendentals (`sin` / `cos` / `exp` /
///   `pow` / `log` / …) are deliberately absent — they can write `errno`, a
///   real memory effect `memory(none)` would misrepresent.
///
/// # Where this catalogue stops
///
/// It covers the libm bindings and nothing else. The **runtime** symbols
/// (`__axle_*`) have their own catalogue on the codegen side (`runtime_attrs`),
/// and the two sets are disjoint by construction — the `_` arm below says why
/// for the symbols that could plausibly appear in both. Nothing mechanical ties
/// a row here to a runtime implementation, because nothing here describes one:
/// every row names a symbol whose body is libm's, vouched for by the IEEE
/// contract and pinned to
/// [`axle_hir::IntrinsicLowering::for_link_name`](axle_hir::IntrinsicLowering::for_link_name)
/// by a test below. A symbol whose body this repository *ships* does not belong
/// here — the catalogue that can be checked against the implementation is the
/// one that should carry it.
fn native_purity(f: &HirFunction) -> Option<PurityInfo> {
    match f.linked_symbol() {
        libm_symbol::SQRT
        | libm_symbol::FABS
        | libm_symbol::FLOOR
        | libm_symbol::CEIL
        | libm_symbol::TRUNC => Some(PurityInfo {
            memory_effect: MemoryEffect::None,
            no_free: true,
            no_sync: true,
        }),
        // The runtime string readers (`axle_string_byte_len` / `_byte_at` /
        // `_char_count_prefix`) are `memory(read)`, but their single authority
        // is the codegen-side runtime catalogue (`runtime_attrs`), which already
        // stamps them — keeping them here too would double-stamp the same decl
        // and reopen a drift channel (CONV §2 SSOT). The libm intrinsics above
        // are *not* in that catalogue, so `native_purity` is their sole home.
        _ => None,
    }
}

fn classify_function(f: &HirFunction, callees: &HashMap<FunctionId, PurityInfo>) -> PurityInfo {
    let mut walker = PurityWalker::new(callees);
    walker.visit_block(&f.body);
    let memory_effect = if walker.observed_side_effect {
        MemoryEffect::Unknown
    } else if walker.observed_memory_read {
        if walker.observed_non_argmem_read {
            // Reads memory, but at least one access is rooted outside
            // the parameter set (a local pointer, a string literal) —
            // the coarse `memory(read)`.
            MemoryEffect::ReadOnly
        } else {
            // Every memory access is reached through the function's own
            // pointer parameters (`self` included) — the sharper
            // `memory(argmem: read)`.
            MemoryEffect::ArgMemRead
        }
    } else {
        MemoryEffect::None
    };
    PurityInfo {
        memory_effect,
        // `no_free` / `no_sync` are claimed ONLY for a body with no observed
        // side effect at all. Drop-insertion and refcount-balance run before
        // this analysis, so a freeing body carries a `Drop*` / `Free*`
        // statement and a thread-shared body an atomic `Refcount{Inc,Dec}`
        // expression — both land in `observed_side_effect`. Gating on it (not
        // on the narrow `has_free` / `has_sync` signals alone, which catch only
        // the legacy `Free` / `Synchronized` shapes) keeps the pass from
        // claiming `nofree` on a destructor that frees its fields (→ LLVM
        // treats freed pre-call memory as live → use-after-free) or `nosync` on
        // an atomic refcount (→ the atomic is reordered → racy refcount). The
        // direction is safe: a side-effecting body merely loses the attribute.
        no_free: !walker.observed_side_effect && !walker.has_free,
        no_sync: !walker.observed_side_effect && !walker.has_sync,
    }
}

struct PurityWalker<'a> {
    /// The summaries known so far, which a direct call composes.
    callees: &'a HashMap<FunctionId, PurityInfo>,
    /// `true` once any expression / statement beyond a read-only shape
    /// is observed (a write, call, allocation, throw, branch, …).
    observed_side_effect: bool,
    /// `true` once a read-only memory access (field / index / deref) is
    /// observed. Only meaningful while `observed_side_effect` is false.
    observed_memory_read: bool,
    /// `true` once a read-only access is rooted outside the parameter
    /// set (a local pointer, a global, a string literal). Distinguishes
    /// `memory(argmem: read)` (all reads param-rooted) from the coarser
    /// `memory(read)`. Only meaningful while `observed_side_effect` is
    /// false.
    observed_non_argmem_read: bool,
    has_free: bool,
    has_sync: bool,
}

impl<'a> PurityWalker<'a> {
    fn new(callees: &'a HashMap<FunctionId, PurityInfo>) -> Self {
        Self {
            callees,
            observed_side_effect: false,
            observed_memory_read: false,
            observed_non_argmem_read: false,
            has_free: false,
            has_sync: false,
        }
    }

    fn visit_block(&mut self, block: &HirBlock) {
        for s in &block.stmts {
            self.visit_stmt(s);
        }
        if let Some(r) = &block.result {
            self.visit_expr(r);
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = &d.init {
                    self.visit_expr(init);
                }
            }
            HirStmtKind::Expression(e) => self.visit_expr(e),
            HirStmtKind::Return(opt) => {
                if let Some(e) = opt {
                    self.visit_expr(e);
                }
            }
            HirStmtKind::Free(_) => {
                self.has_free = true;
                self.observed_side_effect = true;
            }
            HirStmtKind::Synchronized(s) => {
                self.has_sync = true;
                self.observed_side_effect = true;
                self.visit_block(&s.body);
            }
            // Anything that branches / loops / throws / defers / nests is
            // conservatively impure — classifying purely arithmetic bodies is
            // enough for the headline `memory(none)` win. Every compiler-
            // inserted teardown (`Free*` / `Drop*` / `StringFree` /
            // `MutexDestroy` / `StackDtor` / `ReclaimSlot`) is a freeing /
            // side-effecting statement, so landing it here (→
            // `observed_side_effect`) is what withholds `no_free` / `no_sync`
            // from a destructor body — the use-after-free / racy-reorder guard
            // the module doc names. Enumerated (no `_`) so a NEW `HirStmtKind`
            // — in particular a new drop / free kind — breaks this match until
            // it is classified, instead of being silently absorbed as pure.
            HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::TryResources(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {
                self.observed_side_effect = true;
            }
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // A ternary touches no memory itself; its parts fold into the same
        // `observed_*` flags (see the module doc).
        if let HirExprKind::Ternary(t) = &expr.kind {
            self.visit_expr(&t.cond);
            self.visit_expr(&t.then_expr);
            self.visit_expr(&t.else_expr);
            return;
        }
        // Both predicates are themselves recursive, so a single
        // top-level test settles the whole sub-tree: a pure-arith leaf
        // touches no memory; a read-only tree reads but never writes;
        // anything else taints the function as side-effecting.
        if expr.is_pure_arith_leaf() {
            return;
        }
        if expr.is_read_only_expr() {
            self.observed_memory_read = true;
            // A read reached through anything but the function's own
            // pointer parameters (`self` included) forbids the sharper
            // `argmem` claim — claiming argmem on a global / local-rooted
            // read would let LLVM reorder past memory it cannot see.
            if !expr.is_arg_mem_read_expr() {
                self.observed_non_argmem_read = true;
            }
        } else if let Some(stripped) = purity_compose::strip_known_calls(expr, self.callees) {
            self.compose(stripped);
        } else {
            self.observed_side_effect = true;
        }
    }

    /// Fold in what the stripped calls do, then classify what surrounds them
    /// and what they were handed.
    fn compose(&mut self, stripped: Stripped) {
        for callee in &stripped.callees {
            if callee.memory_effect != MemoryEffect::None {
                self.observed_memory_read = true;
                self.observed_non_argmem_read = true;
            }
            self.has_free |= !callee.no_free;
            self.has_sync |= !callee.no_sync;
        }
        self.visit_expr(&stripped.rest);
        for arg in &stripped.args {
            self.visit_expr(arg);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, CmpOp, GlobalId, HirArithBinary, HirCmpBinary, HirConditional,
        HirExprKind, HirFieldExpr, HirFunction, HirIndexExpr, HirLenSource, HirNodeId, HirStmt,
        HirStmtKind, HirType, HirUnaryExpr, LocalId, ParamId, ScalarSignedness, TypeId, UnaryOp,
    };

    use super::*;

    fn make_block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn i32_expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    /// Classify a single-`return <expr>;` body through the real
    /// `classify_function` entry point.
    fn classify_return(expr: HirExpr) -> MemoryEffect {
        let body = make_block(vec![HirStmt::new(
            HirStmtKind::Return(Some(expr)),
            Span::dummy(),
        )]);
        let f = HirFunction {
            body,
            ..Default::default()
        };
        classify_function(&f, &HashMap::new()).memory_effect
    }

    fn param_field(param_id: u32) -> HirExpr {
        i32_expr(HirExprKind::Field(HirFieldExpr::new(
            Box::new(i32_expr(HirExprKind::Param(ParamId::new(param_id)))),
            0,
            TypeId::new(1),
        )))
    }

    fn pure_arith_block() -> HirBlock {
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(1)),
        );
        let sum = HirExpr::new(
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
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(sum)), Span::dummy());
        make_block(vec![ret])
    }

    #[test]
    fn pure_arith_body_is_classified_pure() {
        let empty = HashMap::new();
        let mut walker = PurityWalker::new(&empty);
        walker.visit_block(&pure_arith_block());
        assert!(!walker.observed_side_effect);
        assert!(!walker.has_free);
        assert!(!walker.has_sync);
    }

    #[test]
    fn deref_param_body_is_classified_arg_mem_read() {
        // `return *p;` — reads only through a pointer parameter → argmem.
        let deref = i32_expr(HirExprKind::Deref(Box::new(i32_expr(HirExprKind::Param(
            ParamId::new(0),
        )))));
        assert_eq!(classify_return(deref), MemoryEffect::ArgMemRead);
    }

    #[test]
    fn field_read_of_param_is_classified_arg_mem_read() {
        // `return p.field;` — a field read rooted at a parameter → argmem.
        assert_eq!(classify_return(param_field(0)), MemoryEffect::ArgMemRead);
    }

    #[test]
    fn index_read_of_param_is_classified_arg_mem_read() {
        // `return p[i];` — receiver and index both param-rooted → argmem.
        let indexed = i32_expr(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(i32_expr(HirExprKind::Param(ParamId::new(0)))),
            idx: Box::new(i32_expr(HirExprKind::Param(ParamId::new(1)))),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }));
        assert_eq!(classify_return(indexed), MemoryEffect::ArgMemRead);
    }

    /// `return x < 0 ? -x : x;`
    #[test]
    fn ternary_over_pure_operands_is_classified_memory_none() {
        let x = || i32_expr(HirExprKind::Param(ParamId::new(0)));
        let cond = i32_expr(HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Less,
            lhs: Box::new(x()),
            rhs: Box::new(i32_expr(HirExprKind::IntLiteral(0))),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::default(),
        }));
        let neg_x = i32_expr(HirExprKind::Unary(HirUnaryExpr {
            op: UnaryOp::Neg,
            operand: Box::new(x()),
        }));
        let ternary = i32_expr(HirExprKind::Ternary(HirConditional {
            cond: Box::new(cond),
            then_expr: Box::new(neg_x),
            else_expr: Box::new(x()),
        }));
        assert_eq!(classify_return(ternary), MemoryEffect::None);
    }

    /// `return p < 0 ? p.field : p;` — each branch is judged on its own.
    #[test]
    fn ternary_reading_a_param_field_in_one_branch_is_classified_arg_mem_read() {
        let p = || i32_expr(HirExprKind::Param(ParamId::new(0)));
        let cond = i32_expr(HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Less,
            lhs: Box::new(p()),
            rhs: Box::new(i32_expr(HirExprKind::IntLiteral(0))),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::default(),
        }));
        let ternary = i32_expr(HirExprKind::Ternary(HirConditional {
            cond: Box::new(cond),
            then_expr: Box::new(param_field(0)),
            else_expr: Box::new(p()),
        }));
        assert_eq!(classify_return(ternary), MemoryEffect::ArgMemRead);
    }

    #[test]
    fn local_field_read_is_classified_read_only_not_argmem() {
        // `return local.field;` — a local pointer may alias a global /
        // capture, so the read stays the coarse `memory(read)`.
        let local_field = i32_expr(HirExprKind::Field(HirFieldExpr::new(
            Box::new(i32_expr(HirExprKind::Local(LocalId::new(0)))),
            0,
            TypeId::new(1),
        )));
        assert_eq!(classify_return(local_field), MemoryEffect::ReadOnly);
    }

    #[test]
    fn global_read_of_a_constant_is_classified_memory_none() {
        // `return GLOBAL;` — a global use materialises its stamped constant;
        // no load.
        let global = i32_expr(HirExprKind::Global(GlobalId::new(0)));
        assert_eq!(classify_return(global), MemoryEffect::None);
    }

    /// A native binding whose linked symbol is a faithful libm op is
    /// whitelisted `memory(none)` (pure math, frees nothing, no atomics).
    #[test]
    fn test_native_purity_libm_sqrt_is_memory_none() {
        let mut f = HirFunction {
            name: "sqrt".into(),
            link_name: Some("sqrt".into()),
            ..Default::default()
        };
        f.is_native = true;
        let info = native_purity(&f).expect("sqrt is whitelisted");
        assert_eq!(info.memory_effect, MemoryEffect::None);
        assert!(info.no_free);
        assert!(info.no_sync);
    }

    /// A runtime string reader is NOT in `native_purity`: its single authority
    /// is the codegen-side runtime catalogue (`runtime_attrs`), which stamps its
    /// `memory(read)`. Keeping it here too would double-stamp the declaration
    /// (SSOT drift), so `native_purity` returns `None` for it.
    #[test]
    fn test_native_purity_string_reader_is_not_whitelisted_here() {
        use axle_common::abi::symbol as sym;
        let mut f = HirFunction {
            name: sym::STRING_BYTE_LEN.into(),
            ..Default::default()
        };
        f.is_native = true;
        assert!(native_purity(&f).is_none());
    }

    /// A transcendental can set `errno`, so none is whitelisted — the
    /// conservative `None` leaves it with `nounwind` only. `memory(none)` on
    /// one of these would license LLVM to fold two calls into one and to sink
    /// the `errno` write out of existence.
    #[test]
    fn test_native_purity_transcendental_is_not_whitelisted() {
        for symbol in ["sin", "cos", "tan", "exp", "pow", "log", "log2", "log10"] {
            let mut f = HirFunction {
                name: symbol.into(),
                link_name: Some(symbol.into()),
                ..Default::default()
            };
            f.is_native = true;
            assert!(
                native_purity(&f).is_none(),
                "{symbol} can set errno and must not be claimed memory(none)"
            );
        }
    }

    /// The whitelist's justification, made mechanical: every symbol vouched for
    /// here is one the compiler already lowers to a pure `@llvm.<op>.f64`
    /// intrinsic, so the native declaration and the intrinsic form carry the
    /// same summary. A symbol added here without that lowering would be a
    /// `memory(none)` claim resting on nothing but the author's reading of a
    /// foreign body.
    #[test]
    fn test_native_purity_whitelist_matches_the_pure_intrinsic_set() {
        use axle_hir::IntrinsicLowering;

        let candidates = [
            libm_symbol::SQRT,
            libm_symbol::FABS,
            libm_symbol::FLOOR,
            libm_symbol::CEIL,
            libm_symbol::TRUNC,
        ];
        for symbol in candidates {
            let mut f = HirFunction {
                name: symbol.into(),
                link_name: Some(symbol.into()),
                ..Default::default()
            };
            f.is_native = true;
            assert_eq!(
                native_purity(&f).is_some(),
                IntrinsicLowering::for_link_name(symbol).is_some(),
                "{symbol}: the purity whitelist and the pure-intrinsic set must \
                 name the same symbols — the first is justified by the second"
            );
        }
    }

    #[test]
    fn free_stmt_taints_function() {
        let dummy = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let body = make_block(vec![HirStmt::new(HirStmtKind::Free(dummy), Span::dummy())]);
        let empty = HashMap::new();
        let mut walker = PurityWalker::new(&empty);
        walker.visit_block(&body);
        assert!(walker.observed_side_effect);
        assert!(walker.has_free);
    }

    /// The purity table's two write windows compose in either evaluation
    /// order, which is what lets `nofree`'s schedule row be optional.
    ///
    /// Run second, `raise_no_free` must not clear the `memory_effect` the
    /// body-local classification reached. Run first, `run` must not clear the
    /// `no_free` it raised. A pass that installed a whole summary through
    /// either door would fail one of the two.
    #[test]
    fn test_purity_the_two_write_windows_compose_in_either_order() {
        // `Break` is outside every read-shaped whitelist; a `Global` read is not.
        let effecting = || HirFunction {
            id: FunctionId::new(0),
            name: "breaks".into(),
            body: make_block(vec![HirStmt::new(HirStmtKind::Break, Span::dummy())]),
            ..Default::default()
        };

        // The reading is per field with an absent key meaning the default, so
        // that is what is compared: `run` storing nothing and `run` storing the
        // default are the same answer, and a test that compared entries would
        // hold for a door that had overwritten one with the other.
        let effect_of = |program: &HirProgram| {
            program
                .purity
                .get(&FunctionId::new(0))
                .map_or_else(|| PurityInfo::default().memory_effect, |p| p.memory_effect)
        };
        let frees = |program: &HirProgram| {
            program
                .purity
                .get(&FunctionId::new(0))
                .is_some_and(|p| p.no_free)
        };

        let mut classified_only = HirProgram::new();
        classified_only.push_function(effecting());
        run(&mut classified_only);
        let classified = effect_of(&classified_only);

        let mut classify_first = HirProgram::new();
        classify_first.push_function(effecting());
        run(&mut classify_first);
        raise_no_free(&mut classify_first, [FunctionId::new(0)]);

        let mut raise_first = HirProgram::new();
        raise_first.push_function(effecting());
        raise_no_free(&mut raise_first, [FunctionId::new(0)]);
        run(&mut raise_first);

        for (order, program) in [
            ("classify then raise", classify_first),
            ("raise then classify", raise_first),
        ] {
            assert!(frees(&program), "{order}: the raise must survive");
            assert_eq!(
                effect_of(&program),
                classified,
                "{order}: the body-local classification must survive"
            );
        }
    }

    /// `raise_no_free` mints an entry for a function `run` declined to
    /// classify, whose other fields are then the conservative default — which
    /// is the answer an absent key already carried.
    ///
    /// This is why the table's contract is per field and never per entry: the
    /// presence of an entry proves nothing was proven.
    #[test]
    fn test_purity_raise_no_free_mints_a_conservative_entry() {
        let mut program = HirProgram::new();
        assert!(!program.purity.contains_key(&FunctionId::new(7)));
        raise_no_free(&mut program, [FunctionId::new(7)]);
        let entry = program
            .purity
            .get(&FunctionId::new(7))
            .expect("the door mints the entry it writes into");
        assert!(entry.no_free);
        assert_eq!(entry.memory_effect, PurityInfo::default().memory_effect);
    }

    /// The door raises and never clears: asking twice, and asking for a
    /// function that already has it, leaves the flag where it is.
    #[test]
    fn test_purity_raise_no_free_is_idempotent() {
        let mut program = HirProgram::new();
        raise_no_free(&mut program, [FunctionId::new(1)]);
        raise_no_free(&mut program, [FunctionId::new(1), FunctionId::new(2)]);
        assert!(program.purity[&FunctionId::new(1)].no_free);
        assert!(program.purity[&FunctionId::new(2)].no_free);
    }

    /// An empty request writes nothing — the shape `nofree` hands over when it
    /// proves nothing, which must not be the same as an entry saying `false`.
    #[test]
    fn test_purity_raise_no_free_of_nothing_writes_nothing() {
        let mut program = HirProgram::new();
        run(&mut program);
        let before = program.purity.len();
        raise_no_free(&mut program, []);
        assert_eq!(program.purity.len(), before);
    }

    /// `top` calls only `mid`, which is `memory(none)`: the composed summary
    /// is `memory(none)` too, and a call to an unclassified callee still
    /// taints the caller.
    #[test]
    fn test_purity_call_to_a_pure_callee_composes() {
        use axle_hir::{HirCallExpr, HirCallTarget};

        let mid = FunctionId::new(1);
        let call = |target| {
            i32_expr(HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(target),
                args: vec![i32_expr(HirExprKind::Param(ParamId::new(0)))],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }))
        };
        let f = HirFunction {
            body: make_block(vec![HirStmt::new(
                HirStmtKind::Return(Some(call(mid))),
                Span::dummy(),
            )]),
            ..Default::default()
        };
        let pure = PurityInfo {
            memory_effect: MemoryEffect::None,
            no_free: true,
            no_sync: true,
        };
        let known = HashMap::from([(mid, pure)]);
        assert_eq!(classify_function(&f, &known), pure);
        assert_eq!(
            classify_function(&f, &HashMap::new()).memory_effect,
            MemoryEffect::Unknown
        );
    }
}
