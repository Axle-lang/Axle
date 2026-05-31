//! Insert end-of-scope cleanup for every local binding that owns
//! a heap allocation :
//!
//! * `HirType::HeapShared` locals → `HirExprKind::RefcountDec`,
//!   which pairs with the codegen-side decrement-and-drop in
//!   `axle_codegen::hir_codegen::alloc::refcount`: when the strong
//!   count reaches zero the codegen block invokes the destructor
//!   (if any) then calls `axle_shared_free`.
//! * `HirType::Array { .. }` locals → `HirStmtKind::Free(local)`,
//!   lowered straight to libc `free()` by codegen. Arrays come
//!   from `malloc<T>(n)` or from rebinding a `T[]` field/local;
//!   without this pass every `let buf : T[] = malloc(…)` leaked.
//!
//! Insertion points (uniform for both kinds):
//!
//! - **Fall-through** at the end of the block that declared the
//!   binding (skipped when the block already ends on a terminator).
//! - **Before `Return`** for every owning binding still in scope.
//!   Bindings that the returned expression still reads are skipped
//!   — the read must outlive the cleanup, or the caller would
//!   receive freed memory.
//! - **Before `Throw`** — same rule.
//!
//! Bindings inherited from the function's parameters are not
//! cleaned up: the caller passed in an existing reference and
//! keeps ownership.
//!
//! Aliasing trap: this is a conservative cleanup, not an alias
//! analysis. `let a : T[] = b;` (where `b : T[]`) treats `a` as
//! its own owner — both `a` and `b` will free the same buffer at
//! scope exit, producing a double-free. Today no production code
//! hits this shape ; if it ever does, the analysis needs an
//! origin map (mirroring `transforms::escape::collector`) that
//! collapses `a` onto `b`'s origin so only one cleanup fires.
//!
//! ## Submodules
//!
//! - [`handle_stmt`] — the per-`HirStmtKind` dispatcher.
//! - [`emit_dec`] — picks `StackDtor` / `FreeArray` / `RefcountDec`
//!   for a single owning binding at scope exit.

mod emit_dec;
mod handle_stmt;

use std::collections::{HashMap, HashSet};

use super::escape::{OriginMap, OriginVariants};
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::visitor::HirStmtRewrite;
use axle_hir::{
    ArrayElementCleanup, ArraySize, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind,
    HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, HirVisit, LocalId, NodeIdAllocator,
    TypeId, TypeIndices,
};

/// `true` for heap-allocated array types — `T[]` with
/// `ArraySize::Dynamic`. Static-size arrays (`i32[5]`, …) come
/// from inline literals laid out on the stack ; calling `free`
/// on them would mistake a stack pointer for a libc heap slot
/// and crash.
fn is_heap_array(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::Array {
            size: ArraySize::Dynamic,
            ..
        }
    )
}

pub fn run(program: &mut HirProgram, errors: &mut Vec<SemanticError>) {
    let mut ids = program.take_node_id_allocator();
    // Snapshot the destructor registry once so the per-function
    // walker can decide between `RefcountDec` / `DtorThenFree` for
    // array-element cleanups without a re-walk.
    let destructors: HashMap<TypeId, ()> = TypeIndices::compute(program)
        .destructors
        .iter()
        .map(|(&t, _)| (t, ()))
        .collect();
    for f in &mut program.functions {
        // A destructor must not decrement `this` — it would re-enter
        // the free path. Codegen invokes dtors with the receiver as
        // a borrow.
        if matches!(f.kind, HirFunctionKind::Destructor { .. }) {
            continue;
        }
        rewrite_function(f, &mut ids, errors, &destructors);
    }
    program.restore_node_id_allocator(ids);
}

fn rewrite_function(
    f: &mut HirFunction,
    ids: &mut NodeIdAllocator,
    errors: &mut Vec<SemanticError>,
    destructors: &HashMap<TypeId, ()>,
) {
    let local_tys: Vec<(LocalId, HirType)> =
        f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    // The escape pass has already rewritten any non-escaping
    // `HeapAlloc` to `StackAlloc` (and scope-local survivors to
    // `ArenaAlloc`), so `AllFour` is the right variant here : the
    // origin map must recognise every allocation kind that can back
    // a `T[]` / `Shared<T>` / class binding.
    let origins = OriginMap::build(&f.body, OriginVariants::AllFour);
    let mut walker = Walker {
        ids,
        scopes: Vec::new(),
        local_tys,
        errors,
        fn_span: f.span,
        loop_scope_depth: Vec::new(),
        origins,
        owned_origins: HashSet::new(),
        destructors,
        stack_dtor_classes: HashMap::new(),
    };
    walker.rewrite_block(&mut f.body);
}

pub(super) struct Walker<'a> {
    pub(super) ids: &'a mut NodeIdAllocator,
    /// Stack of per-block bindings flagged for cleanup. Each entry
    /// stores the local id alone — the type and originating
    /// allocation are resolved at emit time through `local_tys` and
    /// `origins`.
    pub(super) scopes: Vec<Vec<LocalId>>,
    pub(super) local_tys: Vec<(LocalId, HirType)>,
    pub(super) errors: &'a mut Vec<SemanticError>,
    /// Span anchoring `cleanup_local_type_missing` diagnostics when
    /// the per-function local-type table loses a binding registered
    /// in the scope stack. Defends against a pre-pass drift ; never
    /// fires in a sema-clean compilation.
    pub(super) fn_span: Span,
    /// Snapshot of `scopes.len()` taken at the entry of each
    /// enclosing loop body. `Break` / `Continue` flush every
    /// binding registered above the top of this stack so the
    /// allocation each loop iteration owned releases before the
    /// branch out of the loop.
    pub(super) loop_scope_depth: Vec<usize>,
    /// Local-id → originating allocation map shared with the escape
    /// passes. Consumed by `handle_stmt` to recognise `let a = b`
    /// array aliases and emit a single cleanup per underlying
    /// allocation rather than one per binding.
    pub(super) origins: OriginMap,
    /// Set of allocation `HirNodeId`s already claimed by a live
    /// binding in the current cleanup chain. A later alias of the
    /// same origin reuses the existing cleanup rather than emitting
    /// its own free / dec — eliminates the double-free on
    /// `let a : T[] = b`.
    pub(super) owned_origins: HashSet<HirNodeId>,
    /// Class `TypeId`s that own a user destructor. Read at array
    /// cleanup classification time to decide between
    /// `RefcountDec` (for `Shared<U>` elements) and
    /// `DtorThenFree(class)` (for `User<class>` elements with
    /// `~class()`).
    pub(super) destructors: &'a HashMap<TypeId, ()>,
    /// Bindings whose initializer is a `StackAlloc` of a class that
    /// owns a destructor. Their scope-exit cleanup emits
    /// `HirStmtKind::StackDtor { class, ptr }` rather than the
    /// default `RefcountDec` — there's no refcount header on a stack
    /// allocation, just the user-defined dtor that must run before
    /// the frame pops.
    pub(super) stack_dtor_classes: HashMap<LocalId, TypeId>,
}

impl Walker<'_> {
    pub(super) fn fresh_id(&mut self) -> HirNodeId {
        self.ids.fresh()
    }

    /// Emit decs for every shared binding in scope, LIFO, skipping
    /// any that the exit expression still reads — decrementing a
    /// binding the caller is about to read would free its storage
    /// while it's still live.
    pub(super) fn emit_exit_decs(
        &mut self,
        out: &mut Vec<HirStmt>,
        skip: &HashSet<LocalId>,
        span: Span,
    ) {
        let to_dec: Vec<LocalId> = self
            .scopes
            .iter()
            .rev()
            .flat_map(|s| s.iter().rev().copied())
            .filter(|id| !skip.contains(id))
            .collect();
        for local in to_dec {
            let dec = self.mk_dec_stmt(local, span);
            out.push(dec);
        }
    }

    /// Walk a loop body : push the current scope depth so any
    /// `Break` / `Continue` inside the body knows where the loop
    /// frame starts, then walk normally. The pop runs even if the
    /// walk short-circuits because each loop kind owns its own
    /// `walk_loop_body` call.
    pub(super) fn walk_loop_body(&mut self, body: &mut HirBlock) {
        self.loop_scope_depth.push(self.scopes.len());
        self.rewrite_block(body);
        self.loop_scope_depth.pop();
    }

    /// Emit decs for every binding registered inside the enclosing
    /// loop body before a `Break` / `Continue` branches out. The
    /// floor is the scope depth recorded by `walk_loop_body` at
    /// loop entry ; bindings declared in outer scopes are released
    /// by their own scope's fall-through or by the function-exit
    /// chain on `Return` / `Throw`.
    pub(super) fn emit_loop_exit_decs(&mut self, out: &mut Vec<HirStmt>, span: Span) {
        let Some(&floor) = self.loop_scope_depth.last() else {
            return;
        };
        let to_dec: Vec<LocalId> = self
            .scopes
            .iter()
            .enumerate()
            .filter(|(idx, _)| *idx >= floor)
            .rev()
            .flat_map(|(_, s)| s.iter().rev().copied())
            .collect();
        for local in to_dec {
            let dec = self.mk_dec_stmt(local, span);
            out.push(dec);
        }
    }

    /// Returns the class `TypeId` if `decl.init` is a `StackAlloc`
    /// of a class that owns a user destructor. The cleanup pass
    /// pairs that binding with a `HirStmtKind::StackDtor` so the
    /// dtor runs before the frame pops — without this hook the
    /// dtor would never fire for stack-promoted objects.
    pub(super) fn stack_alloc_class_with_dtor(
        &self,
        decl: &axle_hir::HirVariableDecl,
    ) -> Option<TypeId> {
        let init = decl.init.as_ref()?;
        let HirExprKind::StackAlloc(alloc) = &init.kind else {
            return None;
        };
        if self.destructors.contains_key(&alloc.ty) {
            Some(alloc.ty)
        } else {
            None
        }
    }

    /// Pick the per-slot cleanup variant for a dynamic-array
    /// element. The order matters : `Shared<U>` shapes match before
    /// the dtor lookup so a `Shared<UserClass>` with `~Class()`
    /// routes through the refcount path (the runtime's drop branch
    /// calls the dtor) rather than calling the dtor twice.
    pub(super) fn classify_array_element(&self, elem: &HirType) -> ArrayElementCleanup {
        if matches!(elem, HirType::HeapShared(_)) {
            return ArrayElementCleanup::RefcountDec;
        }
        if let Some(class) = elem.peel_class_id() {
            if self.destructors.contains_key(&class) {
                return ArrayElementCleanup::DtorThenFree(class);
            }
        }
        ArrayElementCleanup::None
    }
}

impl HirStmtRewrite for Walker<'_> {
    /// Scope-managing block walk: push a cleanup frame, rewrite each
    /// statement, then append fall-through decs (LIFO) for every
    /// binding the frame owns — unless the block ends on a terminator
    /// (a trailing dec after `return` / `throw` / `break` / `continue`
    /// would be unreachable IR).
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        self.scopes.push(Vec::new());

        let mut rewritten: Vec<HirStmt> = Vec::with_capacity(block.stmts.len() + 2);
        let stmts = std::mem::take(&mut block.stmts);
        for stmt in stmts {
            self.rewrite_stmt(stmt, &mut rewritten);
        }

        let ends_on_terminator = matches!(
            rewritten.last().map(|s| &s.kind),
            Some(HirStmtKind::Return(_))
                | Some(HirStmtKind::Throw(_))
                | Some(HirStmtKind::Break)
                | Some(HirStmtKind::Continue)
        );

        let scope = match self.scopes.pop() {
            Some(s) => s,
            None => {
                self.errors
                    .push(SemanticError::drop_insertion_scope_imbalance(self.fn_span));
                Vec::new()
            }
        };
        if !ends_on_terminator {
            for &local in scope.iter().rev() {
                let dec = self.mk_dec_stmt(local, block.span);
                rewritten.push(dec);
            }
        }
        block.stmts = rewritten;
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        self.handle_stmt(stmt, out);
    }
}

/// Collect every `LocalId` referenced (read) anywhere inside `expr`.
fn collect_locals(expr: &HirExpr) -> HashSet<LocalId> {
    let mut v = LocalCollector::default();
    v.visit_expr(expr);
    v.locals
}

#[derive(Default)]
struct LocalCollector {
    locals: HashSet<LocalId>,
}

impl HirVisit for LocalCollector {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = expr.kind {
            self.locals.insert(id);
        }
    }
}
