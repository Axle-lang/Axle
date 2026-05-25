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

use std::collections::{HashMap, HashSet};

use super::escape::{OriginMap, OriginVariants};
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{
    ArrayElementCleanup, ArraySize, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind,
    HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, HirVisit, LocalId, TypeId, TypeIndices,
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
    let mut cursor = program.next_node_id;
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
        rewrite_function(f, &mut cursor, errors, &destructors);
    }
    program.next_node_id = cursor;
}

fn rewrite_function(
    f: &mut HirFunction,
    cursor: &mut u32,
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
        cursor,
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
    walker.walk_block(&mut f.body);
}

struct Walker<'a> {
    cursor: &'a mut u32,
    /// Stack of per-block bindings flagged for cleanup. Each entry
    /// stores the local id alone — the type and originating
    /// allocation are resolved at emit time through `local_tys` and
    /// `origins`.
    scopes: Vec<Vec<LocalId>>,
    local_tys: Vec<(LocalId, HirType)>,
    errors: &'a mut Vec<SemanticError>,
    /// Span anchoring `cleanup_local_type_missing` diagnostics when
    /// the per-function local-type table loses a binding registered
    /// in the scope stack. Defends against a pre-pass drift ; never
    /// fires in a sema-clean compilation.
    fn_span: Span,
    /// Snapshot of `scopes.len()` taken at the entry of each
    /// enclosing loop body. `Break` / `Continue` flush every
    /// binding registered above the top of this stack so the
    /// allocation each loop iteration owned releases before the
    /// branch out of the loop.
    loop_scope_depth: Vec<usize>,
    /// Local-id → originating allocation map shared with the escape
    /// passes. Consumed by [`Self::handle_stmt`] to recognise
    /// `let a = b` array aliases and emit a single cleanup per
    /// underlying allocation rather than one per binding.
    origins: OriginMap,
    /// Set of allocation `HirNodeId`s already claimed by a live
    /// binding in the current cleanup chain. A later alias of the
    /// same origin reuses the existing cleanup rather than emitting
    /// its own free / dec — eliminates the double-free on
    /// `let a : T[] = b`.
    owned_origins: HashSet<HirNodeId>,
    /// Class `TypeId`s that own a user destructor. Read at array
    /// cleanup classification time to decide between
    /// `RefcountDec` (for `Shared<U>` elements) and
    /// `DtorThenFree(class)` (for `User<class>` elements with
    /// `~class()`).
    destructors: &'a HashMap<TypeId, ()>,
    /// Bindings whose initializer is a `StackAlloc` of a class that
    /// owns a destructor. Their scope-exit cleanup emits
    /// `HirStmtKind::StackDtor { class, ptr }` rather than the
    /// default `RefcountDec` — there's no refcount header on a stack
    /// allocation, just the user-defined dtor that must run before
    /// the frame pops.
    stack_dtor_classes: HashMap<LocalId, TypeId>,
}

impl<'a> Walker<'a> {
    fn fresh_id(&mut self) -> HirNodeId {
        let id = HirNodeId::new(*self.cursor);
        *self.cursor += 1;
        id
    }

    fn walk_block(&mut self, block: &mut HirBlock) {
        self.scopes.push(Vec::new());

        let mut rewritten: Vec<HirStmt> = Vec::with_capacity(block.stmts.len() + 2);
        let stmts = std::mem::take(&mut block.stmts);
        for stmt in stmts {
            self.handle_stmt(stmt, &mut rewritten);
        }

        // Appending fall-through decs after a terminator would
        // produce unreachable IR and break codegen's invariant that
        // a terminator is the last stmt of its block.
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

    fn handle_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                // Track every binding whose type carries a heap
                // allocation we own. The emit-site looks the type
                // back up to pick the right cleanup shape
                // (`RefcountDec` / `FreeArray` / `LibcFree`).
                if let Some(class) = self.stack_alloc_class_with_dtor(&decl) {
                    self.stack_dtor_classes.insert(decl.local, class);
                    match self.scopes.last_mut() {
                        Some(scope) => scope.push(decl.local),
                        None => self.errors.push(
                            SemanticError::drop_insertion_scope_imbalance(self.fn_span),
                        ),
                    }
                    out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                    return;
                }
                if matches!(decl.ty, HirType::HeapShared(_)) || is_heap_array(&decl.ty) {
                    // Origin collapse only applies to single-owner
                    // backings : a `T[]` libc buffer is freed once
                    // regardless of how many local names reach it,
                    // so aliasing must not multiply the `free`. A
                    // `Shared<T>` binding is the opposite — each
                    // alias is a distinct refcount slot tracked by
                    // `transforms::refcount_balance`, so every
                    // alias keeps its own scope-exit dec.
                    let collapse_eligible = is_heap_array(&decl.ty);
                    let origin = if collapse_eligible {
                        decl.init
                            .as_ref()
                            .and_then(|init| self.origins.resolve(init))
                    } else {
                        None
                    };
                    let is_alias = matches!(origin, Some(o) if self.owned_origins.contains(&o));
                    if !is_alias {
                        if let Some(o) = origin {
                            self.owned_origins.insert(o);
                        }
                        match self.scopes.last_mut() {
                            Some(scope) => scope.push(decl.local),
                            None => self.errors.push(
                                SemanticError::drop_insertion_scope_imbalance(self.fn_span),
                            ),
                        }
                    }
                }
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            }
            HirStmtKind::Return(expr) => {
                let referenced = expr.as_ref().map(collect_locals).unwrap_or_default();
                self.emit_exit_decs(out, &referenced, span);
                out.push(HirStmt::new(HirStmtKind::Return(expr), span));
            }
            HirStmtKind::Throw(expr) => {
                let referenced = collect_locals(&expr);
                self.emit_exit_decs(out, &referenced, span);
                out.push(HirStmt::new(HirStmtKind::Throw(expr), span));
            }
            HirStmtKind::If(mut s) => {
                self.walk_block(&mut s.then_block);
                if let Some(b) = s.else_block.as_mut() {
                    self.walk_block(b);
                }
                if let Some(else_if) = s.else_if.as_mut() {
                    let inner =
                        std::mem::replace(else_if.as_mut(), HirStmt::new(HirStmtKind::Error, span));
                    let mut scratch = Vec::new();
                    self.handle_stmt(inner, &mut scratch);
                    if let Some(first) = scratch.into_iter().next() {
                        *else_if.as_mut() = first;
                    }
                }
                out.push(HirStmt::new(HirStmtKind::If(s), span));
            }
            HirStmtKind::While(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::While(s), span));
            }
            HirStmtKind::DoWhile(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::DoWhile(s), span));
            }
            HirStmtKind::ForLoop(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForLoop(s), span));
            }
            HirStmtKind::ForOf(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForOf(s), span));
            }
            HirStmtKind::ForIn(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForIn(s), span));
            }
            HirStmtKind::Break => {
                self.emit_loop_exit_decs(out, span);
                out.push(HirStmt::new(HirStmtKind::Break, span));
            }
            HirStmtKind::Continue => {
                self.emit_loop_exit_decs(out, span);
                out.push(HirStmt::new(HirStmtKind::Continue, span));
            }
            HirStmtKind::Switch(mut s) => {
                for case in &mut s.cases {
                    self.walk_block(&mut case.body);
                }
                if let Some(b) = s.default.as_mut() {
                    self.walk_block(b);
                }
                out.push(HirStmt::new(HirStmtKind::Switch(s), span));
            }
            HirStmtKind::Block(mut b) => {
                self.walk_block(&mut b);
                out.push(HirStmt::new(HirStmtKind::Block(b), span));
            }
            HirStmtKind::TryCatch(mut s) => {
                self.walk_block(&mut s.try_block);
                for c in &mut s.catches {
                    self.walk_block(&mut c.body);
                }
                out.push(HirStmt::new(HirStmtKind::TryCatch(s), span));
            }
            HirStmtKind::Synchronized(mut s) => {
                self.walk_block(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::Synchronized(s), span));
            }
            other => out.push(HirStmt::new(other, span)),
        }
    }

    /// Emit decs for every shared binding in scope, LIFO, skipping
    /// any that the exit expression still reads — decrementing a
    /// binding the caller is about to read would free its storage
    /// while it's still live.
    fn emit_exit_decs(&mut self, out: &mut Vec<HirStmt>, skip: &HashSet<LocalId>, span: Span) {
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
    fn walk_loop_body(&mut self, body: &mut HirBlock) {
        self.loop_scope_depth.push(self.scopes.len());
        self.walk_block(body);
        self.loop_scope_depth.pop();
    }

    /// Emit decs for every binding registered inside the enclosing
    /// loop body before a `Break` / `Continue` branches out. The
    /// floor is the scope depth recorded by `walk_loop_body` at
    /// loop entry ; bindings declared in outer scopes are released
    /// by their own scope's fall-through or by the function-exit
    /// chain on `Return` / `Throw`.
    fn emit_loop_exit_decs(&mut self, out: &mut Vec<HirStmt>, span: Span) {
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

    fn mk_dec_stmt(&mut self, local: LocalId, span: Span) -> HirStmt {
        // The binding's recorded type drives the emitted cleanup
        // shape. Reaching this code with a `LocalId` the function
        // never declared means the scope tracker drifted from the
        // function's local table — surface a typed diagnostic and
        // emit an `Error` statement so the rest of the block still
        // walks.
        let Some(local_ty) = self
            .local_tys
            .iter()
            .find(|(id, _)| *id == local)
            .map(|(_, ty)| ty.clone())
        else {
            self.errors.push(SemanticError::cleanup_local_type_missing(
                local.0,
                self.fn_span,
            ));
            return HirStmt::new(HirStmtKind::Error, span);
        };
        let inner = HirExpr::new(
            self.fresh_id(),
            span,
            local_ty.clone(),
            HirExprKind::Local(local),
        );
        if let Some(&class) = self.stack_dtor_classes.get(&local) {
            // A binding ends up in `stack_dtor_classes` only when
            // its init is `HirExprKind::StackAlloc(...)` of a user
            // class with a registered destructor — never a heap
            // array. The invariant is documented in
            // `stack_alloc_class_with_dtor` ; this assert pins it
            // so a future change to that helper can't silently
            // route a dynamic array through `StackDtor` (which
            // would call the dtor on the array head pointer and
            // skip the per-slot walk).
            debug_assert!(
                !is_heap_array(&local_ty),
                "stack_dtor binding {local:?} is a dynamic array — \
                 stack_alloc_class_with_dtor should never register \
                 array bindings"
            );
            return HirStmt::new(HirStmtKind::StackDtor { class, ptr: inner }, span);
        }
        // Dynamic arrays own a libc buffer ; the element type
        // discriminator picks the per-slot release shape so a
        // `Shared<U>[]` releases each refcount and a `User<U>[]`
        // with `~U()` calls the destructor per slot before the
        // buffer is freed.
        if let HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } = &local_ty
        {
            let element_cleanup = self.classify_array_element(elem);
            return HirStmt::new(
                HirStmtKind::FreeArray {
                    ptr: inner,
                    element_cleanup,
                },
                span,
            );
        }
        let class_id = inner.ty.peel_class_id();
        let dec = HirExpr::new(
            self.fresh_id(),
            span,
            HirType::Unit,
            HirExprKind::RefcountDec {
                class_id,
                inner: Box::new(inner),
            },
        );
        HirStmt::new(HirStmtKind::Expression(dec), span)
    }

    /// Returns the class `TypeId` if `decl.init` is a `StackAlloc`
    /// of a class that owns a user destructor. The cleanup pass
    /// pairs that binding with a `HirStmtKind::StackDtor` so the
    /// dtor runs before the frame pops — without this hook the
    /// dtor would never fire for stack-promoted objects.
    fn stack_alloc_class_with_dtor(&self, decl: &axle_hir::HirVariableDecl) -> Option<TypeId> {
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
    fn classify_array_element(&self, elem: &HirType) -> ArrayElementCleanup {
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
