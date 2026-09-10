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
//!   literals + `self`. No memory is touched (`memory(none)`).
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
//! A **native** (`@link_name` / runtime) declaration has no analysable body,
//! so `classify_function` cannot classify it. [`native_purity`] is the
//! per-symbol whitelist that vouches for the ones whose foreign effect IS
//! known: the faithful, errno-free libm ops the compiler already lowers to a
//! pure `@llvm.<op>.f64` intrinsic (`memory(none)`), and the runtime string
//! readers (`memory(read)`). It is **conservative** — a symbol absent from the
//! whitelist gets no entry, so codegen leaves it with just the `nounwind`
//! every native carries. An attribute that over-states a foreign body's purity
//! is a miscompile the verifier cannot catch, so a symbol is whitelisted only
//! when its effect is provably no more than the claim, and every transcendental
//! that may set `errno` stays out.
//!
//! [`HirExpr::is_pure_arith_leaf`]: axle_hir::HirExpr::is_pure_arith_leaf
//! [`HirExpr::is_read_only_expr`]: axle_hir::HirExpr::is_read_only_expr
//! [`HirExpr::is_arg_mem_read_expr`]: axle_hir::HirExpr::is_arg_mem_read_expr

use axle_common::abi::libm_symbol;
use axle_hir::analysis::{MemoryEffect, PurityInfo};
use axle_hir::{HirBlock, HirExpr, HirFunction, HirProgram, HirStmt, HirStmtKind};

pub(crate) fn run(program: &mut HirProgram) {
    let mut entries = Vec::new();
    for f in &program.functions {
        let info = if f.is_native {
            // A native FFI declaration has no analysable body; only the
            // per-symbol whitelist can vouch for its effects.
            match native_purity(f) {
                Some(info) => info,
                None => continue,
            }
        } else {
            let info = classify_function(f);
            if info == PurityInfo::default() {
                continue;
            }
            info
        };
        entries.push((f.id, info));
    }
    for (id, info) in entries {
        program.purity.insert(id, info);
    }
}

/// Per-symbol purity whitelist for a **native** declaration, keyed on its
/// linked C / runtime symbol (`@link_name`, else the bare name). Returns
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
/// The runtime string readers (`axle_string_byte_len` / `_byte_at` /
/// `_char_count_prefix`) are `memory(read)` too, but their single authority is
/// the codegen-side runtime catalogue (`runtime_attrs`) — stamping them here as
/// well would double-stamp the same declaration and reopen a drift channel.
fn native_purity(f: &HirFunction) -> Option<PurityInfo> {
    let symbol = f.link_name.as_deref().unwrap_or(f.name.as_str());
    match symbol {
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

fn classify_function(f: &HirFunction) -> PurityInfo {
    let mut walker = PurityWalker::default();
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

#[derive(Default)]
struct PurityWalker {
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

impl PurityWalker {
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
        } else {
            self.observed_side_effect = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::HirLenSource;
    use axle_hir::LocalId;
    use axle_hir::ScalarSignedness;

    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, GlobalId, HirArithBinary, HirExprKind, HirFieldExpr, HirFunction, HirIndexExpr,
        HirNodeId, HirStmt, HirStmtKind, HirType, ParamId, TypeId,
    };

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
        classify_function(&f).memory_effect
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
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(sum)), Span::dummy());
        make_block(vec![ret])
    }

    #[test]
    fn pure_arith_body_is_classified_pure() {
        let mut walker = PurityWalker::default();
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
        }));
        assert_eq!(classify_return(indexed), MemoryEffect::ArgMemRead);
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
    fn global_read_is_not_classified_arg_mem_read() {
        // `return GLOBAL;` — a global read is not argument memory
        // (`is_read_only_expr` rejects `Global`, so it lands in Unknown).
        let global = i32_expr(HirExprKind::Global(GlobalId::new(0)));
        assert_ne!(classify_return(global), MemoryEffect::ArgMemRead);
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

    /// A transcendental (`sin`) can set `errno`, so it is deliberately NOT
    /// whitelisted — the conservative `None` leaves it with `nounwind` only.
    #[test]
    fn test_native_purity_transcendental_is_not_whitelisted() {
        let mut f = HirFunction {
            name: "sin".into(),
            link_name: Some("sin".into()),
            ..Default::default()
        };
        f.is_native = true;
        assert!(native_purity(&f).is_none());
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
        let mut walker = PurityWalker::default();
        walker.visit_block(&body);
        assert!(walker.observed_side_effect);
        assert!(walker.has_free);
    }
}
