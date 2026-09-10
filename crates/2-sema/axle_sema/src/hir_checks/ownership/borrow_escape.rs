//! Borrow-escape check (**E0513**).
//!
//! A `borrowed` / `mut` reference is a **second-class** reference: it
//! is valid only for the duration of the call that lent it. The flow
//! lattice tracks consume / use-after-free *within* a function but,
//! deliberately, does no region inference — so a borrow that is
//! *returned* or *stored into a field* would outlive the owner with no
//! diagnostic — the dangling-borrow hole.
//!
//! This check closes that hole without lifetimes by forbidding the
//! escape positions outright: only `own` and `Shared<T>` may outlive
//! the call. A borrow that needs to escape must be received as one of
//! those instead.
//!
//! Entry invariant: the HIR is built and ownership-annotated.
//! Exit invariant: every escape of a reference-typed `borrowed`/`mut`
//! binding to a location that outlives the call — `return <borrow>`, the
//! implicit return of a function-body tail expression (`fn f() : Box { b }`),
//! or a store into a field / array element / through a pointer
//! (`obj.f = b`, `arr[i] = b`, `*p = b`) — has surfaced E0513. (`spawn`
//! capture is the same class of escape but is rejected upstream as
//! E0509.)
//!
//! A return position (explicit `return` or the body tail) that is itself
//! control flow in value position (`return cond ? a : b`, a `match`/`if`/
//! `??` whose branches are borrows, or a value block) is destructured into
//! its branches: each branch is itself a return position, so a borrow
//! laundered through a conditional is caught.
//!
//! Two deliberate exemptions keep the rule non-breaking:
//! - **The receiver `self` is never a borrow binding here.** Returning
//!   `self` for method chaining (the builder pattern, pervasive in the
//!   stdlib) is sound — the caller owns the receiver and gets back a
//!   reference to its own live object.
//! - **Only reference-typed borrows are tracked.** A `borrowed i32`
//!   (or any primitive / `TypeParam` / `string`) is passed by value;
//!   returning or storing it copies the value, never a dangling
//!   pointer.
//!
//! Out-of-scope / deliberately-conservative edges:
//! - **Interior address-of (`return &p.field`) is not modelled.** Reading
//!   a *value* out of a borrow (`p.field`, `p.method()`, `p as T`) is
//!   always legal — the value is copied out. Taking the *address* of an
//!   interior field (`&p.field`) would produce a pointer into the borrowed
//!   object that dangles past the call, but `&expr` producing a `ptr<T>`
//!   is already `unsafe`-gated in surface Axle (the
//!   `check_no_raw_ptr_outside_unsafe` seam / E0707), so the user has
//!   crossed an explicit `unsafe` barrier before this position is even
//!   reachable. The borrow-escape guarantee is therefore stated for safe
//!   code; an interior `&p.field` escape is the responsibility of the
//!   `unsafe` block that took the address.
//! - **The flat alias tracking assumes per-function-unique `LocalId`s.**
//!   `borrow_locals` grows in source order and is never cleared at a branch
//!   exit, so an alias established inside one branch stays marked for the
//!   rest of the body. This is sound *only* because a `LocalId` is minted
//!   once per `let` and never reused across scopes within a function — two
//!   distinct source bindings never collide on the same id. The flow lattice
//!   that would be needed to clear an alias at scope exit lives in
//!   `ownership::flow`; this plain walker does not need it under the
//!   unique-id invariant. A `debug_assert!` in [`check_function`] pins that
//!   invariant so a future slot-reuse pass cannot silently invalidate the
//!   analysis.
//! - **A store into a stack-local array / through a stack pointer is
//!   rejected conservatively.** `arr[i] = b` / `*p = b` surface E0513
//!   without distinguishing the destination's memory tier: a store into a
//!   strictly stack-local `arr` does not actually let `b` outlive the call
//!   and is in fact safe, but is rejected anyway. This errs toward
//!   rejecting safe code (never toward missing an escape) — the correct
//!   side for a defensive check — because the destination's tier is
//!   stamped elsewhere and threading it here would only *relax* the rule.

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_hir::visitor;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind, HirType, PlaceRef,
};
use axle_hir_facts::ownership::escape;

use crate::error::SemanticError;

/// Run the borrow-escape check on one user function.
pub(crate) fn check_function(
    program: &axle_hir::HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // Reference-typed `borrowed`/`mut` params (the receiver `self`
    // exempted). Empty → no borrow can escape, nothing to walk.
    let mut borrow_params: HashMap<u32, String> = HashMap::new();
    let receiver = f.receiver_param();
    for p in &f.params {
        let is_borrow = matches!(
            p.ownership,
            OwnershipKind::Borrowed | OwnershipKind::Mutable
        );
        if is_borrow
            && Some(p.id) != receiver
            // A value type that owns nothing is not a reference: it is
            // copied into the slot it is stored in, so no borrow is left
            // addressing the caller's. The exemption stops where
            // ownership starts — a struct holding a `string` still needs
            // `own`, because its copy duplicates the handle.
            && is_escapable_ref(&p.ty)
            && !program.is_inert_value_ty(&p.ty)
        {
            borrow_params.insert(p.id.0, p.name.clone());
        }
    }
    if borrow_params.is_empty() {
        return;
    }

    // The flat alias tracking (never cleared at a branch exit) is sound
    // only while every `LocalId` is unique within the function — two
    // source bindings must never share an id. Pin that invariant in debug
    // builds so a future slot-reuse pass cannot silently invalidate the
    // analysis (see the module doc).
    debug_assert!(
        {
            let mut seen = HashSet::new();
            f.locals.iter().all(|l| seen.insert(l.id.0))
        },
        "borrow_escape assumes per-function-unique LocalIds; a duplicate id \
         would make the flat alias tracking unsound"
    );

    let mut visitor = BorrowEscapeVisitor {
        borrow_params,
        borrow_locals: HashMap::new(),
        errors,
    };
    // The function body's tail expression is an implicit return: the
    // builder lifts `fn f() : Box { b }` into `block.result`, not a
    // `Return` statement, so the generic walk only sees it as an ordinary
    // `visit_expr` (never an escape position). Treat it as a return here.
    if let Some(tail) = &f.body.result {
        visitor.flag_if_returned(tail);
    }
    visitor::walk_hir_block(&mut visitor, &f.body);
}

/// A type whose value is a *caller-owned second-class borrow* that must
/// not escape its owner — the escape gate that backs E0513. Primitives,
/// `string`, `TypeParam`, raw `ptr<T>` (already `unsafe`-gated), tuples,
/// ranges, and SIMD vectors are passed by value and are excluded.
///
/// Deliberate exclusions (documented so a future reader doesn't "fix"
/// them into the gate):
/// - **`Array` (`T[]`)** — a dynamic array is a fat pointer, but Axle does
///   **not** model an array parameter as a second-class borrow: the stdlib
///   routinely forwards and stores array params (e.g.
///   `ByteArrayInputStream.constructor(data : i8[])` stores `data` into a
///   field, `ArrayList`/`HashSet` swap backing arrays). Treating them as
///   escapable would reject that idiomatic ownership transfer. Array
///   lifetime is governed by the four-tier / owned-field model, not this
///   gate.
/// - **`Function` / `Task` / `Future`** — an escaping closure / handle is
///   governed by capture-ownership and the concurrency handle model, not
///   by the second-class-borrow escape gate.
pub(crate) fn is_escapable_ref(ty: &HirType) -> bool {
    match ty {
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::ArenaRef(_, _)
        | HirType::User(_) => true,
        // A nullable reference is still a reference once non-null.
        HirType::Nullable(inner) => is_escapable_ref(inner),
        HirType::Array { .. }
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Tuple(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::Ptr(_)
        | HirType::TypeParam(_)
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::Error => false,
    }
}

struct BorrowEscapeVisitor<'a> {
    /// `ParamId.0` → name for every tracked borrow parameter.
    borrow_params: HashMap<u32, String>,
    /// `LocalId.0` → name for locals directly aliasing a borrow, via
    /// either the `let r = p;` initialiser or a later `r = p;`
    /// assignment; a `r = <non-borrow>;` clears the alias. Grown as
    /// declarations and assignments are walked in source order, which
    /// guarantees an alias is seen before any escape that uses it.
    borrow_locals: HashMap<u32, String>,
    errors: &'a mut Vec<SemanticError>,
}

impl BorrowEscapeVisitor<'_> {
    /// `Some(name)` when `expr` *is* a tracked borrow binding directly
    /// (a bare `Param`/`Local` reference). A value read out of the
    /// borrow (`p.field`, `p.method()`, `p as T`) is NOT a binding —
    /// copying a value out of a borrow is always legal.
    fn borrow_name(&self, place: PlaceRef) -> Option<&str> {
        match place {
            PlaceRef::Param(id) => self.borrow_params.get(&id.0).map(String::as_str),
            PlaceRef::Local(id) => self.borrow_locals.get(&id.0).map(String::as_str),
            _ => None,
        }
    }

    /// Push E0513 when `expr` is a tracked borrow binding escaping
    /// through `via` (the escape position, phrased for the diagnostic).
    fn flag_if_borrow(&mut self, expr: &HirExpr, via: &'static str) {
        if let Some(name) = expr.as_place().and_then(|p| self.borrow_name(p)) {
            self.errors
                .push(SemanticError::borrow_escapes_owner(name, via, expr.span));
        }
    }

    /// Flag a borrow escaping through a return position (explicit `return`
    /// or the function-body tail expression). When the returned expression
    /// is control flow in value position (`cond ? a : b`, an `if`/`match`/
    /// `??` whose branches are the value, or a value-`Block` — a `match` arm
    /// whose body is a block), each value-out sub-expression is itself a
    /// return position: recurse through [`escape::for_each_value_out`] so a
    /// borrow laundered through a conditional *or* a block tail escapes exactly
    /// as a bare `return <borrow>` would. `for_each_value_out` descends the
    /// value-`Block` tail that `ControlFlowRef::for_each_branch` omits, which
    /// is what closes the Block-tail escape (a borrow returned via a
    /// block-bodied `match` arm).
    fn flag_if_returned(&mut self, expr: &HirExpr) {
        if escape::for_each_value_out(expr, |sub| self.flag_if_returned(sub)) {
            return;
        }
        self.flag_if_borrow(expr, "returned");
    }
}

impl HirVisit for BorrowEscapeVisitor<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            // `let r = p;` — a local that directly aliases a borrow
            // binding joins the tracked set, so escaping `r` is caught.
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = &decl.init {
                    if let Some(name) = init.as_place().and_then(|p| self.borrow_name(p)) {
                        let name = name.to_string();
                        self.borrow_locals.insert(decl.local.0, name);
                    }
                }
            }
            // `return <borrow>` — the borrow outlives the call. Routed
            // through `flag_if_returned` so a borrow laundered by a
            // value-position conditional (`return cond ? a : b`) is caught
            // in each branch, not silently passed through.
            HirStmtKind::Return(Some(e)) => self.flag_if_returned(e),
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // `obj.field = <borrow>` / `arr[i] = <borrow>` / `*p = <borrow>`
        // — storing the borrow into a location that outlives the call
        // persists it past the owner's lifetime. (`spawn f(<borrow>)` is
        // a sibling escape, but it is already rejected upstream as E0509
        // by `dispatch::concurrency::check_spawn_borrow_capture`, so it
        // is not re-checked here. Throwing a borrow would escape via the
        // unwind path, but exceptions are not first-class values that a
        // `borrowed` parameter can hold today, so that position is
        // unreachable in surface syntax.)
        if let HirExprKind::Assign(a) = &expr.kind {
            if let Some(via) = escape::classify_escape(&a.target).diagnostic_via() {
                // A `Shared<T>` value stored into a *field* or an
                // *array element* is co-ownership, not an escaping borrow:
                // `refcount_balance::balance_assign` rides a strong-count inc
                // on both `Field` and `Index` stores and the owner's
                // destructor decrements it, so the value outlives the call
                // legitimately (refcounted, never dangling). A pointer
                // (`Deref`) store carries no inc, so a `Shared` stored there
                // stays flagged.
                let co_owned_store = matches!(a.value.ty, HirType::HeapShared(_))
                    && matches!(a.target, HirLValue::Field { .. } | HirLValue::Index { .. });
                if !co_owned_store {
                    self.flag_if_borrow(&a.value, via);
                }
            }
            // `r = p;` — an assignment (alongside the `let r = p`
            // initialiser) of a tracked borrow into a bare local aliases
            // the borrow, so escaping `r` afterwards is caught. The dual
            // `r = <non-borrow>;` clears any stale alias so a freshly
            // re-bound `r` reads as an ordinary owned local, not a borrow.
            if let HirLValue::Local(id) = &a.target {
                let aliased = a
                    .value
                    .as_place()
                    .and_then(|p| self.borrow_name(p))
                    .map(str::to_owned);
                match aliased {
                    Some(name) => {
                        self.borrow_locals.insert(id.0, name);
                    }
                    None => {
                        self.borrow_locals.remove(&id.0);
                    }
                }
            }
        }
        // `obj.f += <borrow>` / `arr[i] += <borrow>` / `*p += <borrow>`
        // — a compound assignment is a read-modify-write that stores
        // the combined value back into a location outliving the call,
        // so the borrow on the right-hand side escapes exactly as in the
        // plain-assign case. A compound into a bare local stays in-frame
        // (`escape_via` returns `None`) and never establishes a clean
        // alias, so no alias-tracking is needed here.
        if let HirExprKind::Compound(c) = &expr.kind {
            if let Some(via) = escape::classify_escape(&c.target).diagnostic_via() {
                self.flag_if_borrow(&c.value, via);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::FunctionId;
    use axle_hir::HirFunctionKind;
    use axle_hir::HirLenSource;
    use axle_hir::HirProgram;
    use axle_hir::HirTypeDef;
    use axle_hir::LocalId;

    use super::*;
    use crate::error::ErrorCode;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirConditional, HirNodeId, HirParameter, ParamId, TypeId};

    const BOX_TY: TypeId = TypeId::new(1);

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A `Box`-typed expression reading the borrow parameter `b` (id 0).
    fn read_borrow_param() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::User(BOX_TY),
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    /// `fn f(b: Box) : Box { <body, with the given tail result> }`.
    fn borrow_fn(body_stmts: Vec<HirStmt>, tail: Option<HirExpr>) -> HirFunction {
        let body = match tail {
            Some(t) => HirBlock::with_result(body_stmts, t, sp()),
            None => HirBlock::new(body_stmts, sp()),
        };
        HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "b".into(),
                ty: HirType::User(BOX_TY),
                ownership: OwnershipKind::Borrowed,
                ..Default::default()
            }],
            return_type: HirType::User(BOX_TY),
            body,
            ..Default::default()
        }
    }

    fn has_e0513(errors: &[SemanticError]) -> bool {
        errors.iter().any(|e| e.code == ErrorCode::E0513)
    }

    /// A program in which `BOX_TY` is a **class** — a reference type, so
    /// the gate applies to it. The value-type exemption is keyed on the
    /// definition, so these hand-built functions need one to read.
    fn program_with_box_class() -> axle_hir::HirProgram {
        let mut program = HirProgram::default();
        while program.types.len() <= BOX_TY.0 as usize {
            program.push_type(HirTypeDef::Class {
                name: format!("T{}", program.types.len()),
                base: None,
                traits: vec![],
                fields: vec![],
                methods: vec![],
                type_params: vec![],
                type_args: vec![],
                template_id: None,
                span: sp(),
                facts: Default::default(),
            });
        }
        program
    }

    /// `fn f(b: Box) : Box { b }` — the borrow escapes through the implicit
    /// tail-expression return (Finding 1). Must surface E0513.
    #[test]
    fn test_return_borrow_tail_expr_emits_e0513() {
        let f = borrow_fn(vec![], Some(read_borrow_param()));
        let mut errors = Vec::new();
        check_function(&program_with_box_class(), &f, &mut errors);
        assert!(
            has_e0513(&errors),
            "tail-expression return of a borrow must emit E0513; got {errors:?}"
        );
    }

    /// `fn f(b: Box) : Box { return b; }` — the explicit-return path stays
    /// covered after routing through `flag_if_returned`.
    #[test]
    fn test_return_borrow_statement_emits_e0513() {
        let ret = HirStmt::new(HirStmtKind::Return(Some(read_borrow_param())), sp());
        let f = borrow_fn(vec![ret], None);
        let mut errors = Vec::new();
        check_function(&program_with_box_class(), &f, &mut errors);
        assert!(
            has_e0513(&errors),
            "explicit return of a borrow must emit E0513; got {errors:?}"
        );
    }

    /// `fn f(b: Box) : Box { b ? b : b }` — a borrow laundered through a
    /// value-position ternary tail escapes via each branch (Finding 2).
    #[test]
    fn test_return_borrow_via_ternary_tail_emits_e0513() {
        let ternary = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::User(BOX_TY),
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(read_borrow_param()),
                then_expr: Box::new(read_borrow_param()),
                else_expr: Box::new(read_borrow_param()),
            }),
        );
        let f = borrow_fn(vec![], Some(ternary));
        let mut errors = Vec::new();
        check_function(&program_with_box_class(), &f, &mut errors);
        assert!(
            has_e0513(&errors),
            "borrow laundered through a ternary tail must emit E0513; got {errors:?}"
        );
    }

    /// `fn f(b: Box) : i32 { b.n }` is *not* expressible as a borrow tail
    /// here because reading a value out of a borrow is not a place binding;
    /// the closest negative is a function with no borrow param at all, which
    /// must stay clean — a primitive `borrowed` is passed by value.
    #[test]
    fn test_return_borrowed_primitive_is_clean() {
        let lit = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "b".into(),
                ty: HirType::I32,
                ownership: OwnershipKind::Borrowed,
                ..Default::default()
            }],
            return_type: HirType::I32,
            body: HirBlock::with_result(vec![], lit, sp()),
            ..Default::default()
        };
        let mut errors = Vec::new();
        check_function(&program_with_box_class(), &f, &mut errors);
        assert!(
            !has_e0513(&errors),
            "returning a value out of a primitive borrow must stay clean; got {errors:?}"
        );
    }

    /// A bare `Box`-typed expression reading the borrow param (the
    /// receiver shared by the store tests).
    fn assign_stmt(target: HirLValue, value: HirExpr) -> HirStmt {
        let assign = HirExpr::new(
            HirNodeId::new(3),
            sp(),
            HirType::User(BOX_TY),
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    /// A placeholder receiver expression for a store target (an array /
    /// pointer the borrow is stored into). Its concrete shape is
    /// irrelevant — only the lvalue *kind* drives `escape_via`.
    fn placeholder_recv() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(4),
            sp(),
            HirType::User(BOX_TY),
            HirExprKind::IntLiteral(0),
        )
    }

    /// `arr[i] = b` — storing a borrow into an array element persists it
    /// past the owner's lifetime (Finding 5/6). Must surface E0513.
    #[test]
    fn test_store_borrow_in_array_element_emits_e0513() {
        let target = HirLValue::Index {
            receiver: Box::new(placeholder_recv()),
            idx: Box::new(HirExpr::new(
                HirNodeId::new(5),
                sp(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            )),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: HirLenSource::Unknown,
        };
        let f = borrow_fn(vec![assign_stmt(target, read_borrow_param())], None);
        let mut errors = Vec::new();
        check_function(&program_with_box_class(), &f, &mut errors);
        assert!(
            has_e0513(&errors),
            "store of a borrow into an array element must emit E0513; got {errors:?}"
        );
    }

    /// `*p = b` — storing a borrow through a pointer persists it past the
    /// owner's lifetime. Must surface E0513.
    #[test]
    fn test_store_borrow_through_pointer_emits_e0513() {
        let target = HirLValue::Deref(Box::new(placeholder_recv()));
        let f = borrow_fn(vec![assign_stmt(target, read_borrow_param())], None);
        let mut errors = Vec::new();
        check_function(&program_with_box_class(), &f, &mut errors);
        assert!(
            has_e0513(&errors),
            "store of a borrow through a pointer must emit E0513; got {errors:?}"
        );
    }

    /// `local = b` — storing a borrow into a bare local stays in-frame
    /// (`escape_via` returns `None`), so it does NOT escape. The local
    /// rebinds as an alias, but with no later escape it must stay clean.
    #[test]
    fn test_store_borrow_into_bare_local_is_clean() {
        let target = HirLValue::Local(LocalId::new(7));
        let f = borrow_fn(vec![assign_stmt(target, read_borrow_param())], None);
        let mut errors = Vec::new();
        check_function(&program_with_box_class(), &f, &mut errors);
        assert!(
            !has_e0513(&errors),
            "storing a borrow into a bare local stays in-frame; got {errors:?}"
        );
    }
}
