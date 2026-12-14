//! Per-function purity / memory-effect classification.
//!
//! Targets `memory(...)` LLVM attributes, `nofree`, `nosync`.
//! Populates [`HirProgram::purity`] with a [`PurityInfo`] per
//! function that codegen can consume to attach the matching
//! attribute.
//!
//! A body over a whitelist of effect-free expression shapes maps to one of
//! three refined effects; anything that assigns, calls, indexes for write,
//! allocates, throws, loops or recurses falls back to `Unknown` — the
//! conservative attribute LLVM treats as full r/w.
//!
//! # Branching bodies
//!
//! An `if` / `else if` chain, a `match` over scalar patterns and an early
//! `return` are classified by walking **every** path: each condition, scrutinee,
//! guard, arm and block is folded into the same flags, so the verdict is the
//! union of what any path can do and the claim is no stronger than the
//! coarsest one. A path that writes, calls an unsummarised callee, allocates or
//! throws taints the whole function exactly as it does in a flat body.
//!
//! What keeps this sound without a fixed point over control flow:
//!
//! - No loop is admitted and a call composes only through a callee that
//!   already has a summary, so a recursive body is never classified and every
//!   classified path ends.
//! - A local is bound once and never reassigned (an assignment is a write), so a
//!   path-sensitive value never has to be tracked.
//! - A block in statement or expression position stays `Unknown`: it is how an
//!   `unsafe` region lowers when it owns scope state, and the walk cannot tell
//!   that block from a plain one.
//! - The bounds trap of an element read is the one the flat body already
//!   accepts; a read-only function carries no `mustprogress`, so the optimiser
//!   cannot delete a trap on the strength of an unused result.
//!
//! The refined effects ride sound over-approximations, so a body they classify
//! provably performs no more than the named effect.
//!
//! `no_free` / `no_sync` are claimed only for a body with **no observed side
//! effect at all**: every freeing operation (`Free`, the drop-insertion
//! `Drop*` / `Free*`) and every synchronising one (`Synchronized`, an atomic
//! `Refcount{Inc,Dec}`) sets `observed_side_effect`, so the gate keeps `nofree`
//! off a field-freeing destructor (a use-after-free the optimiser would be free
//! to introduce) and `nosync` off a thread-shared atomic refcount (a racy
//! reorder). A side-effecting body simply loses the two flags — the memory-safe
//! direction.
//!
//! The broader call-graph `nofree` is a separate stamp raised by
//! [`super::nofree`]; this pass owns only the body-local classification.
//!
//! ## Native whitelist
//!
//! A **native** (`@link(symbol = …)` / runtime) declaration has no analysable
//! body, so [`classify_function`] cannot classify it. [`native_purity`] is the
//! per-symbol whitelist that vouches for the ones whose foreign effect IS
//! known, and it holds exactly two families, both libm: the faithful ops the
//! compiler lowers to a pure `@llvm.<op>.{f32,f64}` intrinsic, and the operations
//! whose only effect is an `errno` write ([`libm_symbol::ERRNO_ONLY`]). Both
//! are `memory(none)`.
//!
//! The runtime symbols are the codegen-side catalogue's
//! (`runtime_attrs`) and are deliberately absent here — a declaration stamped
//! from two catalogues is a drift channel with no diagnostic.
//!
//! It is **conservative** — a symbol absent from the whitelist gets no entry,
//! so codegen leaves it with just the `nounwind` every native carries. An
//! attribute that over-states a foreign body's purity is a miscompile the
//! verifier cannot catch, so a symbol is whitelisted only when its effect is
//! provably no more than the claim.
//!
//! The `errno` family earns it because nothing Axle compiles can observe the
//! write (see [`libm_symbol::ERRNO_ONLY`]); a libm function with any other
//! effect would stay out.

use std::collections::HashMap;

use axle_common::abi::libm_symbol;
use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{MemoryEffect, PurityInfo};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind};

use crate::hir_analyses::purity_compose::{self, Stripped};

mod patterns;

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
        .filter_map(|f| native_purity(f).map(|info| (f.id, info)))
        .collect();
    // A body's summary reads its direct callees' (`purity_compose`), so the
    // table is iterated to its fixed point. It starts from "nothing is known"
    // and each round can only improve an entry, so it stops; the bound is the
    // longest call chain, which the function count caps. The table is updated
    // in place rather than through the kernel's round-by-round fixpoint: a
    // caller classified after its callee in the same round reads the callee's
    // new entry, so a chain declared bottom-up settles in one round instead of
    // one per link, and no round copies the table.
    for _ in 0..=program.functions.len() {
        let mut changed = false;

        for f in program.iter_user_functions() {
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
pub(in crate::hir_analyses) fn raise_no_free(
    program: &mut HirProgram,
    proven: impl IntoIterator<Item = FunctionId>,
) {
    for id in proven {
        program.purity.entry(id).or_default().no_free = true;
    }
}

/// Per-symbol purity whitelist for a **native** declaration, keyed on its
/// linked symbol (`@link(symbol = …)`, else the bare name). `None` — codegen
/// then stamps only `nounwind` — for every symbol not proven pure here.
///
/// Two families are claimed `memory(none)`, because an over-claim on a foreign
/// body miscompiles silently:
///
/// - the faithful libm ops the compiler already lowers to a pure
///   `@llvm.<op>` intrinsic
///   ([`axle_hir_core::tables::intrinsics::IntrinsicLowering::for_symbol`], pinned
///   by a test below);
/// - the `errno`-only family ([`libm_symbol::ERRNO_ONLY`]): the one memory
///   effect is the `errno` write, which no Axle code reads, whereas LLVM's own
///   inference leaves them `memory(errnomem: write)` and blocks merging and
///   hoisting the calls.
///
/// The catalogue stops at libm. The runtime symbols (`__axle_*`) have their own
/// on the codegen side (`runtime_attrs`), disjoint by construction: listing
/// them here would double-stamp them. A symbol whose body this repository
/// ships belongs in that checkable catalogue, not here.
fn native_purity(f: &HirFunction) -> Option<PurityInfo> {
    libm_symbol::claims_no_memory_effect(f.linked_symbol()).then_some(PurityInfo {
        memory_effect: MemoryEffect::None,
        no_free: true,
        no_sync: true,
    })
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

    // A struct taken as the address of the caller's storage — a `mut`
    // parameter or a read-only one — is read through that address wherever the
    // body uses the parameter, and a bare use of it is a leaf the walk takes
    // for a register read. Claiming no memory effect would let the optimiser
    // drop the store that fills the storage or the copy.
    let reads_through_a_parameter_pointer = f.params.iter().any(|p| p.passing.is_through_pointer());

    let memory_effect = match memory_effect {
        MemoryEffect::None if reads_through_a_parameter_pointer => MemoryEffect::ArgMemRead,
        other => other,
    };
    PurityInfo {
        memory_effect,

        // `no_free` / `no_sync` are claimed only for a body with no observed side
        // effect: a freeing body carries a `Drop*` / `Free*` statement and a
        // thread-shared one an atomic refcount. Claiming either wrongly is a
        // use-after-free / racy reorder, so the safe direction loses the attribute.
        no_free: !walker.observed_side_effect && !walker.has_free,
        no_sync: !walker.observed_side_effect && !walker.has_sync,
    }
}

struct PurityWalker<'a> {
    /// The summaries known so far, which a direct call composes.
    callees: &'a HashMap<FunctionId, PurityInfo>,
    /// `true` once any expression / statement beyond a read-only shape
    /// is observed (a write, call, allocation, throw, loop, …).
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
            HirStmtKind::If(branch) => self.visit_if(branch),
            // Anything that loops / throws / defers / nests is conservatively
            // impure, and every compiler-inserted teardown is a freeing
            // statement, so landing it here withholds `no_free` from a
            // destructor. Enumerated (no `_`) so a new `HirStmtKind` must be classified.
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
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

    /// Every path of an `if` chain: the condition, the `then` block and the
    /// `else` arm, each folded into the same flags.
    fn visit_if(&mut self, branch: &HirIfStmt) {
        self.visit_expr(&branch.condition);
        self.visit_block(&branch.then_block);
        match &branch.else_arm {
            Some(HirElse::Block(block)) => self.visit_block(block),
            Some(HirElse::ElseIf(chained)) => self.visit_stmt(chained),
            None => {}
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // A ternary touches no memory itself; its parts fold into the same
        // `observed_*` flags.
        if let HirExprKind::Ternary(t) = &expr.kind {
            self.visit_expr(&t.cond);
            self.visit_expr(&t.then_expr);
            self.visit_expr(&t.else_expr);
            return;
        }

        if let HirExprKind::Match(matched) = &expr.kind {
            self.visit_match(matched);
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
    use axle_hir::expr::HirMatch;
    use axle_hir::expr::HirMatchArm;
    use axle_hir::pattern::HirPattern;
    use axle_hir_core::ids::{GlobalId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::{ArithOp, CmpOp, IncDecOp, UnaryOp};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{AccessBytes, HirLenSource, ParamPassing};

    use axle_hir::expr::{
        HirArithBinary, HirAssignExpr, HirCallExpr, HirCallTarget, HirCmpBinary, HirConditional,
        HirExprKind, HirFieldExpr, HirIncDecExpr, HirIndexExpr, HirLValue, HirUnaryExpr,
    };
    use axle_hir::program::{HirFunction, HirParameter};
    use axle_hir::stmt::{HirLoopMeta, HirStmt, HirStmtKind, HirWhileStmt};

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

    /// `fn f(p, q) { return p + q; }` with `p` held behind a pointer — a
    /// read-only address or a `mut` one: the body shows no memory access, yet
    /// `p` is loaded through that pointer.
    #[test]
    fn test_classify_bare_use_of_a_through_pointer_param_is_arg_mem_read() {
        let param = |id: u32, passing: ParamPassing| HirParameter {
            id: ParamId::new(id),
            passing,
            ..Default::default()
        };
        let f = |first: ParamPassing| HirFunction {
            params: vec![param(0, first), param(1, ParamPassing::ByValue)],
            body: pure_arith_block(),
            ..Default::default()
        };
        let by_value = classify_function(&f(ParamPassing::ByValue), &HashMap::new());
        assert_eq!(by_value.memory_effect, MemoryEffect::None);
        for pointer in [ParamPassing::ByReadOnlyAddress, ParamPassing::ByAddress] {
            let lent = classify_function(&f(pointer), &HashMap::new());
            assert_eq!(lent.memory_effect, MemoryEffect::ArgMemRead, "{pointer:?}");
        }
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
            exactness: Default::default(),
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
            link_symbol: Some("sqrt".into()),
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

    fn native_libm(symbol: &str) -> HirFunction {
        HirFunction {
            name: symbol.into(),
            link_symbol: Some(symbol.into()),
            is_native: true,
            ..Default::default()
        }
    }

    /// The transcendentals write nothing but `errno`, which no Axle code reads,
    /// so each is claimed `memory(none)` — the claim that lets LLVM merge two
    /// calls on the same operands and hoist one out of a loop.
    #[test]
    fn test_native_purity_errno_only_libm_is_memory_none() {
        for symbol in libm_symbol::ERRNO_ONLY {
            let info = native_purity(&native_libm(symbol))
                .unwrap_or_else(|| panic!("{symbol} writes only errno and must be whitelisted"));
            assert_eq!(info.memory_effect, MemoryEffect::None, "{symbol}");
            assert!(info.no_free && info.no_sync, "{symbol}");
        }
    }

    /// The family is closed over the symbols `libm_symbol` names: a libm
    /// function outside it, and a libc function with a real memory effect,
    /// keep the conservative default. Without this half the family test would
    /// pass on a whitelist that vouched for every native.
    #[test]
    fn test_native_purity_symbol_outside_the_errno_family_stays_unclaimed() {
        for symbol in [
            "strtod", "frexp", "modf", "lgamma", "memcpy", "getenv", "__f64Sin",
        ] {
            assert!(
                native_purity(&native_libm(symbol)).is_none(),
                "{symbol} is not an errno-only libm op and must keep the default"
            );
        }
    }

    /// `run` hands the whitelist only the native declarations: a native `sin`
    /// is summarised, a native outside the family is not.
    #[test]
    fn test_run_stamps_a_native_sin_and_leaves_an_unlisted_native_bare() {
        let mut p = HirProgram::new();
        let sin = p.push_function(native_libm("sin"));
        let strtod = p.push_function(native_libm("strtod"));
        run(&mut p);
        assert_eq!(
            p.purity.get(&sin).map(|info| info.memory_effect),
            Some(MemoryEffect::None)
        );
        assert!(!p.purity.contains_key(&strtod));
    }

    /// The two families are disjoint: the errno-only symbols never lower to an
    /// intrinsic, and the intrinsic ones are not listed twice.
    #[test]
    fn test_errno_only_family_is_disjoint_from_the_intrinsic_set() {
        use axle_hir_core::tables::intrinsics::IntrinsicLowering;

        for symbol in libm_symbol::ERRNO_ONLY {
            assert!(
                IntrinsicLowering::for_symbol(symbol).is_none(),
                "{symbol} lowers to an intrinsic and belongs to the other family"
            );
        }
    }

    /// The first family's justification, made mechanical: every symbol vouched
    /// for outside [`libm_symbol::ERRNO_ONLY`] is one the compiler already
    /// lowers to a pure `@llvm.<op>.{f32,f64}` intrinsic, so the native declaration
    /// and the intrinsic form carry the same summary. A symbol added there
    /// without that lowering would be a `memory(none)` claim resting on
    /// nothing but the author's reading of a foreign body.
    #[test]
    fn test_native_purity_whitelist_matches_the_pure_intrinsic_set() {
        use axle_hir_core::tables::intrinsics::IntrinsicLowering;

        let candidates = [
            libm_symbol::SQRT,
            libm_symbol::FABS,
            libm_symbol::FLOOR,
            libm_symbol::CEIL,
            libm_symbol::TRUNC,
            libm_symbol::FLOORF,
            libm_symbol::CEILF,
        ];
        for symbol in candidates {
            let mut f = HirFunction {
                name: symbol.into(),
                link_symbol: Some(symbol.into()),
                ..Default::default()
            };
            f.is_native = true;
            assert_eq!(
                native_purity(&f).is_some(),
                IntrinsicLowering::for_symbol(symbol).is_some(),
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
        use axle_hir::expr::{HirCallExpr, HirCallTarget};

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

    /// A chain three bodies deep reaches its top only through the fixpoint: the
    /// leaf is classified first and each caller after it, whatever order the
    /// bodies were pushed in. A single classification round would leave `top`
    /// unclassified.
    #[test]
    fn test_purity_run_composes_a_call_chain_to_its_fixpoint() {
        let mut program = HirProgram::new();
        let leaf = program.push_function(function_returning(i32_expr(HirExprKind::IntLiteral(1))));
        let mid = program.push_function(function_returning(call_to(leaf.0, Vec::new())));
        let top = program.push_function(function_returning(call_to(mid.0, Vec::new())));
        run(&mut program);
        for id in [leaf, mid, top] {
            let info = program
                .purity
                .get(&id)
                .expect("every body of a pure chain is classified");
            assert_eq!(info.memory_effect, MemoryEffect::None, "{id:?}");
            assert!(info.no_free && info.no_sync, "{id:?}");
        }
    }

    fn param_at(id: u32) -> HirExpr {
        i32_expr(HirExprKind::Param(ParamId::new(id)))
    }

    fn call_to(callee: u32, args: Vec<HirExpr>) -> HirExpr {
        i32_expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(callee)),
            args,
            callee_span: Span::dummy(),
            effect: Default::default(),
        }))
    }

    fn function_returning(expr: HirExpr) -> HirFunction {
        HirFunction {
            body: make_block(vec![HirStmt::new(
                HirStmtKind::Return(Some(expr)),
                Span::dummy(),
            )]),
            ..Default::default()
        }
    }

    /// `return p = 1;` writes the parameter. An assignment is not a read, so the
    /// body must not be classified as touching no memory.
    #[test]
    fn test_classify_assign_to_param_is_unknown() {
        let write = i32_expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Param(ParamId::new(0)),
            value: Box::new(i32_expr(HirExprKind::IntLiteral(1))),
        }));
        assert_eq!(classify_return(write), MemoryEffect::Unknown);
    }

    /// `return i++;` writes a local through its increment.
    #[test]
    fn test_classify_incdec_of_local_is_unknown() {
        let bump = i32_expr(HirExprKind::IncDec(HirIncDecExpr {
            exactness: Default::default(),
            target: HirLValue::Local(LocalId::new(0)),
            op: IncDecOp::PostInc,
        }));
        assert_eq!(classify_return(bump), MemoryEffect::Unknown);
    }

    /// A `while` loop may never end: it must not be read as a pure body, since a
    /// `memory(none)` claim would let LLVM delete it.
    #[test]
    fn test_classify_infinite_while_is_unknown() {
        let spin = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: i32_expr(HirExprKind::BoolLiteral(true)),
                body: make_block(vec![]),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let f = HirFunction {
            body: make_block(vec![spin]),
            ..Default::default()
        };
        assert_eq!(
            classify_function(&f, &HashMap::new()).memory_effect,
            MemoryEffect::Unknown
        );
    }

    /// A call through a function value names no body the table can summarise,
    /// so it taints the caller.
    #[test]
    fn test_classify_call_through_function_value_is_unknown() {
        let indirect = i32_expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Indirect(Box::new(param_at(0))),
            args: vec![],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }));
        assert_eq!(classify_return(indirect), MemoryEffect::Unknown);
    }

    /// Freeing a string is a release, so the body may not be claimed `nofree`.
    #[test]
    fn test_classify_string_free_is_unknown_and_forbids_nofree() {
        let release = HirStmt::new(HirStmtKind::StringFree(param_at(0)), Span::dummy());
        let f = HirFunction {
            body: make_block(vec![release]),
            ..Default::default()
        };
        let info = classify_function(&f, &HashMap::new());
        assert_eq!(info.memory_effect, MemoryEffect::Unknown);
        assert!(!info.no_free, "a body that frees a string is not nofree");
    }

    /// A callee that writes memory must not be composed as a read: the caller
    /// would then claim `memory(read)` over a write it performs.
    #[test]
    fn test_classify_call_to_a_writing_callee_is_not_read_only() {
        let writer = PurityInfo {
            memory_effect: MemoryEffect::Unknown,
            no_free: true,
            no_sync: true,
        };
        let f = function_returning(call_to(1, vec![]));
        let known = HashMap::from([(FunctionId::new(1), writer)]);
        assert_eq!(
            classify_function(&f, &known).memory_effect,
            MemoryEffect::Unknown
        );
    }

    /// A callee that only reads keeps its read on the caller.
    #[test]
    fn test_classify_call_to_a_read_only_callee_keeps_the_read() {
        let reader = PurityInfo {
            memory_effect: MemoryEffect::ReadOnly,
            no_free: true,
            no_sync: true,
        };
        let f = function_returning(call_to(1, vec![]));
        let known = HashMap::from([(FunctionId::new(1), reader)]);
        assert_eq!(
            classify_function(&f, &known).memory_effect,
            MemoryEffect::ReadOnly
        );
    }

    /// A composed callee that may free denies `nofree` to its caller.
    #[test]
    fn test_classify_call_to_a_freeing_callee_taints_no_free() {
        let frees = PurityInfo {
            memory_effect: MemoryEffect::None,
            no_free: false,
            no_sync: true,
        };
        let f = function_returning(call_to(1, vec![]));
        let known = HashMap::from([(FunctionId::new(1), frees)]);
        assert!(!classify_function(&f, &known).no_free);
    }

    /// A composed callee that synchronises denies `nosync` to its caller.
    #[test]
    fn test_classify_call_to_a_synchronising_callee_taints_no_sync() {
        let syncs = PurityInfo {
            memory_effect: MemoryEffect::None,
            no_free: true,
            no_sync: false,
        };
        let f = function_returning(call_to(1, vec![]));
        let known = HashMap::from([(FunctionId::new(1), syncs)]);
        assert!(!classify_function(&f, &known).no_sync);
    }

    /// `return pure(i++);`: the argument of a composed call is still evaluated
    /// by the caller, so its write must be seen.
    #[test]
    fn test_classify_side_effect_in_a_pure_callees_argument_is_unknown() {
        let pure = PurityInfo {
            memory_effect: MemoryEffect::None,
            no_free: true,
            no_sync: true,
        };
        let bump = i32_expr(HirExprKind::IncDec(HirIncDecExpr {
            exactness: Default::default(),
            target: HirLValue::Local(LocalId::new(0)),
            op: IncDecOp::PostInc,
        }));
        let f = function_returning(call_to(1, vec![bump]));
        let known = HashMap::from([(FunctionId::new(1), pure)]);
        assert_eq!(
            classify_function(&f, &known).memory_effect,
            MemoryEffect::Unknown
        );
    }

    /// `return c ? (p = 1) : p;` — the write is in one arm of a ternary, and
    /// each arm feeds the same flags.
    #[test]
    fn test_classify_ternary_branch_that_writes_is_unknown() {
        let write = i32_expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Param(ParamId::new(0)),
            value: Box::new(i32_expr(HirExprKind::IntLiteral(1))),
        }));
        let ternary = i32_expr(HirExprKind::Ternary(HirConditional {
            cond: Box::new(i32_expr(HirExprKind::BoolLiteral(true))),
            then_expr: Box::new(write),
            else_expr: Box::new(param_at(0)),
        }));
        assert_eq!(classify_return(ternary), MemoryEffect::Unknown);
    }

    /// `f` calls `g` and `g` calls `f`: neither has a summary to compose, so
    /// both stay unclassified rather than being read as pure.
    #[test]
    fn test_run_mutual_recursion_is_never_classified_pure() {
        let mut caller = function_returning(call_to(1, vec![]));
        caller.id = FunctionId::new(0);
        let mut callee = function_returning(call_to(0, vec![]));
        callee.id = FunctionId::new(1);
        let mut program = HirProgram::new();
        program.functions = vec![caller, callee];
        run(&mut program);
        for id in [0, 1] {
            assert!(
                !program.purity.contains_key(&FunctionId::new(id)),
                "f{id} is part of a call cycle and stays unclassified"
            );
        }
    }

    fn statement(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }

    fn return_of(value: HirExpr) -> HirStmt {
        statement(HirStmtKind::Return(Some(value)))
    }

    fn branch(condition: HirExpr, then_stmts: Vec<HirStmt>, else_arm: Option<HirElse>) -> HirStmt {
        statement(HirStmtKind::If(HirIfStmt {
            condition,
            then_block: make_block(then_stmts),
            else_arm,
        }))
    }

    fn classify_body(stmts: Vec<HirStmt>) -> MemoryEffect {
        let f = HirFunction {
            body: make_block(stmts),
            ..Default::default()
        };
        classify_function(&f, &HashMap::new()).memory_effect
    }

    /// `param < 0`.
    fn is_negative(param: u32) -> HirExpr {
        i32_expr(HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Less,
            lhs: Box::new(param_at(param)),
            rhs: Box::new(i32_expr(HirExprKind::IntLiteral(0))),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::default(),
        }))
    }

    fn element(receiver: HirExpr, idx: HirExpr) -> HirExpr {
        i32_expr(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }))
    }

    fn literal(value: i128) -> HirExpr {
        i32_expr(HirExprKind::IntLiteral(value))
    }

    /// `if (i < 0) { return buf[0]; } return buf[i];` — the `tap` shape.
    fn early_return_reader() -> Vec<HirStmt> {
        vec![
            branch(
                is_negative(1),
                vec![return_of(element(param_at(0), literal(0)))],
                None,
            ),
            return_of(element(param_at(0), param_at(1))),
        ]
    }

    /// `buf[0] = 1;` as an expression statement.
    fn element_store() -> HirStmt {
        statement(HirStmtKind::Expression(i32_expr(HirExprKind::Assign(
            HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(param_at(0)),
                    idx: Box::new(literal(0)),
                    idx_signedness: Default::default(),
                    check: Default::default(),
                    len_source: HirLenSource::Unknown,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(literal(1)),
            },
        ))))
    }

    /// An early return around parameter-rooted reads reaches `argmem: read`:
    /// the `if` statement does not taint the whole body.
    #[test]
    fn test_classify_early_return_over_param_reads_is_arg_mem_read() {
        assert_eq!(
            classify_body(early_return_reader()),
            MemoryEffect::ArgMemRead
        );
    }

    /// The branch's *condition* is one of its paths: a read there counts, even
    /// when both arms are pure. A walk that folds only the arms would claim
    /// `memory(none)` for a function that has already loaded through a
    /// parameter before deciding.
    #[test]
    fn test_classify_if_condition_reading_a_parameter_is_arg_mem_read() {
        let body = vec![branch(
            element(param_at(0), literal(0)),
            vec![return_of(literal(1))],
            None,
        )];
        assert_eq!(classify_body(body), MemoryEffect::ArgMemRead);
    }

    /// `if (x < 0) { return 1; } else { return 2; }` touches no memory.
    #[test]
    fn test_classify_if_else_over_pure_arms_is_memory_none() {
        let body = vec![branch(
            is_negative(0),
            vec![return_of(literal(1))],
            Some(HirElse::Block(make_block(vec![return_of(literal(2))]))),
        )];
        assert_eq!(classify_body(body), MemoryEffect::None);
    }

    /// An `else if` chain is walked arm by arm: the read in the last arm is
    /// the only one, and it decides the verdict.
    #[test]
    fn test_classify_else_if_chain_folds_the_read_of_its_last_arm() {
        let last = branch(
            is_negative(1),
            vec![return_of(literal(2))],
            Some(HirElse::Block(make_block(vec![return_of(element(
                param_at(0),
                param_at(1),
            ))]))),
        );
        let body = vec![branch(
            is_negative(0),
            vec![return_of(literal(1))],
            Some(HirElse::ElseIf(Box::new(last))),
        )];
        assert_eq!(classify_body(body), MemoryEffect::ArgMemRead);
    }

    /// A read through a local-rooted pointer on one path keeps the coarse
    /// `memory(read)`, as it does in a flat body.
    #[test]
    fn test_classify_branch_reading_through_a_local_is_read_only_not_argmem() {
        let through_local = element(i32_expr(HirExprKind::Local(LocalId::new(0))), literal(0));
        let body = vec![
            branch(is_negative(1), vec![return_of(literal(0))], None),
            return_of(through_local),
        ];
        assert_eq!(classify_body(body), MemoryEffect::ReadOnly);
    }

    /// A store on the `then` path taints the function even though the
    /// fall-through path only reads.
    #[test]
    fn test_classify_branch_that_stores_an_element_is_unknown() {
        let body = vec![
            branch(is_negative(1), vec![element_store()], None),
            return_of(element(param_at(0), param_at(1))),
        ];
        assert_eq!(classify_body(body), MemoryEffect::Unknown);
    }

    /// The store sits in the last `else if` arm: every arm is walked, not the
    /// first one that reads clean.
    #[test]
    fn test_classify_store_in_a_late_else_if_arm_is_unknown() {
        let last = branch(is_negative(1), vec![element_store()], None);
        let body = vec![
            branch(
                is_negative(0),
                vec![return_of(literal(1))],
                Some(HirElse::ElseIf(Box::new(last))),
            ),
            return_of(literal(0)),
        ];
        assert_eq!(classify_body(body), MemoryEffect::Unknown);
    }

    /// A call to a function with no summary on one path taints the function.
    #[test]
    fn test_classify_branch_calling_an_unknown_function_is_unknown() {
        let body = vec![
            branch(
                is_negative(1),
                vec![return_of(call_to(1, vec![param_at(0)]))],
                None,
            ),
            return_of(element(param_at(0), param_at(1))),
        ];
        assert_eq!(classify_body(body), MemoryEffect::Unknown);
    }

    /// A loop on any path is `Unknown`: it may never end, and a read-only claim
    /// would let LLVM delete it.
    #[test]
    fn test_classify_branch_holding_a_loop_is_unknown() {
        let spin = statement(HirStmtKind::While(HirWhileStmt {
            condition: i32_expr(HirExprKind::BoolLiteral(true)),
            body: make_block(vec![]),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        }));
        let body = vec![
            branch(is_negative(1), vec![spin], None),
            return_of(literal(0)),
        ];
        assert_eq!(classify_body(body), MemoryEffect::Unknown);
    }

    /// A block statement is how an `unsafe` region lowers, and it is not told
    /// apart from a plain one: it stays `Unknown`.
    #[test]
    fn test_classify_branch_holding_a_block_statement_is_unknown() {
        let nested = statement(HirStmtKind::Block(make_block(vec![return_of(literal(1))])));
        let body = vec![
            branch(is_negative(1), vec![nested], None),
            return_of(literal(0)),
        ];
        assert_eq!(classify_body(body), MemoryEffect::Unknown);
    }

    /// `f` returns `f(x)` on one path: the callee has no summary to compose,
    /// so the recursion is never classified.
    #[test]
    fn test_run_recursion_through_a_branch_is_never_classified() {
        let mut recursive = HirFunction {
            body: make_block(vec![
                branch(is_negative(0), vec![return_of(literal(0))], None),
                return_of(call_to(0, vec![param_at(0)])),
            ]),
            ..Default::default()
        };
        recursive.id = FunctionId::new(0);
        let mut program = HirProgram::new();
        program.functions = vec![recursive];
        run(&mut program);
        assert!(!program.purity.contains_key(&FunctionId::new(0)));
    }

    fn arm(pattern: HirPattern, body: HirExpr) -> HirMatchArm {
        HirMatchArm {
            pattern,
            guard: None,
            body,
            span: Span::dummy(),
        }
    }

    fn match_on_param(arms: Vec<HirMatchArm>) -> HirExpr {
        i32_expr(HirExprKind::Match(HirMatch {
            scrutinee: Box::new(param_at(1)),
            arms,
        }))
    }

    /// A `match` over integer patterns folds each arm: one reads through a
    /// parameter, so the verdict is `argmem: read`.
    #[test]
    fn test_classify_match_over_scalar_patterns_folds_each_arm() {
        let matched = match_on_param(vec![
            arm(HirPattern::IntLiteral(0), literal(7)),
            arm(HirPattern::IntLiteral(1), element(param_at(0), literal(0))),
            arm(HirPattern::Wildcard, literal(0)),
        ]);
        assert_eq!(classify_return(matched), MemoryEffect::ArgMemRead);
    }

    /// A store in one arm taints the whole `match`.
    #[test]
    fn test_classify_match_arm_that_writes_is_unknown() {
        let write = i32_expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Param(ParamId::new(0)),
            value: Box::new(literal(1)),
        }));
        let matched = match_on_param(vec![
            arm(HirPattern::IntLiteral(0), literal(7)),
            arm(HirPattern::Wildcard, write),
        ]);
        assert_eq!(classify_return(matched), MemoryEffect::Unknown);
    }

    /// A constant-equality pattern may compare a string through a runtime call,
    /// so it taints the function whatever the arms do.
    #[test]
    fn test_classify_match_with_a_constant_equality_pattern_is_unknown() {
        let matched = match_on_param(vec![
            arm(
                HirPattern::ConstEq {
                    value: Box::new(literal(3)),
                    scrutinee_nullable: false,
                },
                literal(1),
            ),
            arm(HirPattern::Wildcard, literal(0)),
        ]);
        assert_eq!(classify_return(matched), MemoryEffect::Unknown);
    }
}
