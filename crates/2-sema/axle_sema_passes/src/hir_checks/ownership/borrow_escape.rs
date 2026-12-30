//! Borrow-escape check (**E0513**) — a `borrowed` / `mut` reference is a
//! *second-class* reference: valid only for the duration of the call that lent
//! it.
//!
//! The flow lattice does no region inference, so a borrow that is *returned* or
//! *stored into a field* would outlive its owner with no diagnostic. This check
//! closes that hole without lifetimes by forbidding the escape positions: only
//! `own` and `Shared<T>` may outlive the call.
//!
//! Entry: the HIR is built and ownership-annotated. Exit: every escape of a
//! reference-typed `borrowed`/`mut` binding — `return <borrow>`, the implicit
//! return of a body tail expression, or a store into a field, an array element,
//! through a pointer or over the caller's value (`p = b` for a `mut p`) — has
//! surfaced E0513, and so has every such store of an owning field read out of
//! one. (`spawn` capture is E0509, upstream.)
//!
//! A value-position conditional (`cond ? a : b`, `match`, `if`, `??`, a value
//! block) is destructured into its branches, each a position judged on
//! its own, so a borrow laundered through one is caught and a `Shared<T>`
//! handle in a branch is co-owned like a plain `return`.
//!
//! A literal **stored** hands its holder each value it is given, and the holder
//! may outlive the owner of `b`, or release `b` beside it: `self.pair = (b, 1)`,
//! `self.slots = [b]` and `self.event = Event::Of(b)` are judged as
//! `self.pair.0 = b` is. **Returned**, it only shows `b` to the caller, whose
//! release of it no callee proves, so it stays accepted.
//!
//! Two exemptions: the receiver `self` is never a borrow here (returning it for
//! chaining is sound, the caller owns it), and only **reference-typed** borrows
//! are tracked (`borrowed i32` or `string` is copied).
//!
//! The owning-field rule is the sharp edge: `p.x : i32` is a copy, but
//! `p.store` is the object `p`'s owner releases, so **storing** it gains a
//! second owner and is refused as the borrow is.
//!
//! **Returning** one is the getter shape the receiver exemption admits
//! (`drop_insertion` answers at the caller), and a `Shared<T>` / `Weak<T>`
//! field, or a `Shared<T>` returned whole (`refcount_balance` increments it),
//! is co-owned.
//!
//! Conservative edges: interior address-of (`return &p.field`) is not modelled
//! (`&expr` is `unsafe`-gated, E0707); the flat alias tracking assumes
//! per-function-unique `LocalId`s, pinned by a `debug_assert!`; a store into a
//! stack-local array or through a stack pointer is rejected, erring toward
//! rejecting safe code, never toward missing an escape.

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_hir_core::ids::ParamId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, PlaceRef};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;

use axle_sema_facts::ownership::escape::EscapeKind;

use super::place_aliases::{each_candidate, AliasWalk, PlaceAliases};
use super::projection::field_path;
use crate::error::SemanticError;

/// Run the borrow-escape check on one user function.
pub(crate) fn check_function(
    program: &HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // Reference-typed `borrowed`/`mut` params, `self` exempted.
    let mut borrow_params: HashMap<ParamId, String> = HashMap::new();
    let receiver = f.receiver_param();
    for p in &f.params {
        let is_borrow = matches!(
            p.ownership,
            OwnershipKind::Borrowed | OwnershipKind::Mutable
        );
        if is_borrow
            && Some(p.id) != receiver
            // A value type owning nothing is copied; a struct holding a `string`
            // still needs `own`, its copy duplicating the handle.
            && p.ty.is_escapable_ref()
            && !program.is_inert_value_ty(&p.ty)
        {
            borrow_params.insert(p.id, p.name.clone());
        }
    }
    if borrow_params.is_empty() {
        return;
    }

    // Pins the unique-`LocalId` assumption so a slot-reuse pass cannot silently break the analysis.
    debug_assert!(
        {
            let mut seen = HashSet::new();
            f.locals.iter().all(|l| seen.insert(l.id))
        },
        "borrow_escape assumes per-function-unique LocalIds; a duplicate id \
         would make the flat alias tracking unsound"
    );

    let mut visitor = BorrowEscapeVisitor {
        program,
        borrow_params,
        borrow_locals: PlaceAliases::new(),
        errors,
    };

    // A body tail lives in `block.result`, not a `Return`, so the walk would
    // not see it as an escape position.
    if let Some(tail) = &f.body.result {
        visitor.flag_returned_value(tail);
    }
    visitor::walk_hir_block(&mut visitor, &f.body);
}

/// A borrow some expression carries, named for the diagnostic.
#[derive(Debug, Clone, PartialEq)]
struct Carried {
    name: String,
    shape: BorrowShape,
}

/// What a carried borrow is — which decides the positions it may not reach.
#[derive(Debug, Clone, Copy, PartialEq)]
enum BorrowShape {
    /// The borrowed binding, or a local aliasing it.
    Binding,
    /// An owning field read out of one.
    OwnedField,
    /// The borrow inside a literal, or behind a choice, the binding was given:
    /// storing the binding stores the borrow, returning it shows it.
    Enclosed,
}

/// Where a value leaves the call.
#[derive(Debug, Clone, Copy)]
enum Position {
    /// Into a field, an array element, through a pointer, or over the caller's
    /// value.
    Store,
    /// Out as the function's result.
    Return,
}

impl Carried {
    /// This borrow, held inside the value it was put in rather than being it.
    fn enclosed(self) -> Self {
        let shape = match self.shape {
            BorrowShape::Binding | BorrowShape::Enclosed => BorrowShape::Enclosed,
            BorrowShape::OwnedField => BorrowShape::OwnedField,
        };
        Self { shape, ..self }
    }
}

struct BorrowEscapeVisitor<'a> {
    /// The type table an owning field projection is judged and named against.
    program: &'a HirProgram,
    /// `ParamId` → name for every tracked borrow parameter.
    borrow_params: HashMap<ParamId, String>,
    /// The borrow a local carries via `let r = p;` or `r = p;`. A rebinding to a
    /// non-borrow clears it only on a path that cannot be skipped.
    borrow_locals: PlaceAliases<Carried>,
    errors: &'a mut Vec<SemanticError>,
}

impl BorrowEscapeVisitor<'_> {
    /// Every borrow `expr` may carry: a tracked binding, or an owning field read
    /// out of one. A local bound to several borrows carries each of them. A
    /// value copied out of a borrow carries none.
    fn carried(&self, expr: &HirExpr) -> Vec<Carried> {
        let Some(place) = expr.as_place() else {
            return Vec::new();
        };
        match place {
            // Intermediate fields of any type: `m.inner` still addresses `m`'s storage.
            PlaceRef::Field(_) | PlaceRef::SafeField(_) => {
                if !self.owns_storage(&expr.ty) {
                    return Vec::new();
                }
                let names = each_candidate(self.borrow_locals.widest(), |candidate| {
                    let borrow_root = |root: PlaceRef<'_>| self.borrow_name(root, candidate);
                    field_path(self.program, expr, &borrow_root)
                });
                names
                    .into_iter()
                    .map(|name| Carried {
                        name,
                        shape: BorrowShape::OwnedField,
                    })
                    .collect()
            }
            PlaceRef::Param(id) => self
                .borrow_params
                .get(id)
                .map(|name| Carried {
                    name: name.clone(),
                    shape: BorrowShape::Binding,
                })
                .into_iter()
                .collect(),
            PlaceRef::Local(id) => self.borrow_locals.places(*id).to_vec(),
            PlaceRef::Global(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::SelfExpr
            | PlaceRef::Index(_)
            | PlaceRef::TupleAccess { .. } => Vec::new(),
        }
    }

    /// Every borrow a local bound to `value` carries: those of the place `value` is,
    /// or those of what a literal or a choice puts in the local. A `Shared<T>` put in
    /// a literal is counted there, so it is no borrow any more.
    fn carried_by_a_local(&self, value: &HirExpr) -> Vec<Carried> {
        if value.as_place().is_some() {
            return self.carried(value);
        }
        value
            .values_put_in_place()
            .into_iter()
            .filter(|held| !held.ty.is_strong_refcounted())
            .flat_map(|held| self.carried(held))
            .map(Carried::enclosed)
            .collect()
    }

    /// The name of the tracked borrow `root` is, or `None`. A local that may
    /// carry several borrows answers with its `candidate`th.
    fn borrow_name(&self, root: PlaceRef<'_>, candidate: usize) -> Option<String> {
        match root {
            PlaceRef::Param(id) => self
                .borrow_params
                .get(id)
                .filter(|_| candidate == 0)
                .cloned(),
            PlaceRef::Local(id) => self
                .borrow_locals
                .places(*id)
                .get(candidate)
                .filter(|carried| carried.shape != BorrowShape::Enclosed)
                .map(|carried| carried.name.clone()),
            PlaceRef::Field(_)
            | PlaceRef::SafeField(_)
            | PlaceRef::Global(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::SelfExpr
            | PlaceRef::Index(_)
            | PlaceRef::TupleAccess { .. } => None,
        }
    }

    /// Whether `ty` is storage its owner releases at teardown (a class or an
    /// owning array) rather than a copy or a refcounted handle, `| null` aside.
    ///
    /// Not `Keep::of_stored_type` (E0765): that asks whether a store *takes* the
    /// value; this asks whether the copy *shares* storage the owner releases,
    /// which a value struct holding a resource does. They agree on classes and
    /// arrays.
    fn owns_storage(&self, ty: &HirType) -> bool {
        let handle = match ty {
            HirType::Nullable(inner) => inner,
            other => other,
        };
        let refcounted = matches!(handle, HirType::HeapShared(_) | HirType::HeapWeak(_));
        let owning_ref = ty.is_escapable_ref() && !self.program.is_inert_value_ty(ty);
        (owning_ref && !refcounted) || ty.is_dynamic_array()
    }

    /// Push E0513 when `expr` carries a tracked borrow escaping through `via`.
    /// A store refuses every shape; a return, the binding only.
    /// Each borrow the value may carry is judged on its own.
    fn flag_if_borrow(&mut self, expr: &HirExpr, via: &'static str, position: Position) {
        for carried in self.carried(expr) {
            let error = match (position, carried.shape) {
                (_, BorrowShape::Binding) | (Position::Store, BorrowShape::Enclosed) => {
                    SemanticError::borrow_escapes_owner(&carried.name, via, expr.span)
                }
                (Position::Store, BorrowShape::OwnedField) => {
                    SemanticError::owned_field_of_borrow_escapes(&carried.name, via, expr.span)
                }
                (Position::Return, BorrowShape::OwnedField | BorrowShape::Enclosed) => continue,
            };
            self.errors.push(error);
        }
    }

    /// The store entry: each value `target` comes to hold is judged on its own.
    ///
    /// A `Shared<T>`, `| null` or not, stored into a field, an element or the
    /// caller's value is co-owned (`refcount_balance` increments it); a `Deref` store
    /// carries no increment, so it stays flagged. A part of the caller's value put
    /// back into it (`p = Pair { a: p.a, b: made() }`) gains no second owner.
    fn flag_stored_value(&mut self, target: &HirLValue, value: &HirExpr) {
        let Some(via) = EscapeKind::of_store(target).diagnostic_via() else {
            return;
        };
        let is_counted_there = !matches!(target, HirLValue::Deref(_));
        let overwritten = match target {
            HirLValue::Param(_) => target.root_binding(),
            HirLValue::Local(_)
            | HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        };
        for held in value.values_put_in_place() {
            let co_owned = is_counted_there && held.ty.is_strong_refcounted();
            let put_back = overwritten.is_some() && held.root_binding() == overwritten;
            if !co_owned && !put_back {
                self.flag_if_borrow(held, via, Position::Store);
            }
        }
    }

    /// The return entry. A value-position conditional or block makes each
    /// value-out sub-expression a return position ([`HirExpr::for_each_value_out`]
    /// recurses, the value-`Block` tail that `ControlFlowRef::for_each_branch`
    /// omits included), and each leaf is judged on its own: a `Shared<T>`
    /// parameter or local handed back whole is co-owned, because
    /// `refcount_balance` raises a count for every arm of a branching strong
    /// reference a `return` owns, so only a leaf that is a bare borrow is refused.
    fn flag_returned_value(&mut self, expr: &HirExpr) {
        if expr.for_each_value_out(|leaf| self.flag_returned_value(leaf)) {
            return;
        }
        let co_owned = expr.ty.is_strong_refcounted()
            && matches!(
                expr.as_place(),
                Some(PlaceRef::Param(_) | PlaceRef::Local(_))
            );
        if !co_owned {
            self.flag_if_borrow(expr, "returned", Position::Return);
        }
    }
}

impl AliasWalk for BorrowEscapeVisitor<'_> {
    type Place = Carried;

    fn aliases(&mut self) -> &mut PlaceAliases<Carried> {
        &mut self.borrow_locals
    }

    fn diagnostics(&mut self) -> Option<&mut Vec<SemanticError>> {
        Some(&mut *self.errors)
    }
}

impl HirVisit for BorrowEscapeVisitor<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            // A local aliasing a borrow joins the tracked set.
            HirStmtKind::VariableDecl(decl) => {
                let carried = decl
                    .init
                    .as_ref()
                    .map(|init| self.carried_by_a_local(init))
                    .unwrap_or_default();
                self.borrow_locals.rebind(decl.local, carried);
            }
            // Through `flag_returned_value` so each branch of a conditional is caught.
            HirStmtKind::Return(Some(e)) => self.flag_returned_value(e),
            _ => {}
        }
        self.walk_tracked_stmt(stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // A store into a location outliving the call persists the borrow. `spawn`
        // is the sibling escape (E0509, upstream).
        if let HirExprKind::Assign(a) = &expr.kind {
            self.flag_stored_value(&a.target, &a.value);

            // `r = p;` aliases the borrow; `r = <non-borrow>` clears the stale alias.
            if let HirLValue::Local(id) = &a.target {
                let carried = self.carried_by_a_local(&a.value);
                self.borrow_locals.rebind(*id, carried);
            }
        }

        // A compound store escapes like a plain one; into a bare local it stays in-frame.
        if let HirExprKind::Compound(c) = &expr.kind {
            if let Some(via) = EscapeKind::of_store(&c.target).diagnostic_via() {
                self.flag_if_borrow(&c.value, via, Position::Store);
            }
        }
        self.walk_tracked_expr(expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::verdict::{AccessBytes, HirFunctionKind, HirLenSource};

    use axle_hir::expr::HirConditional;
    use axle_hir::program::{HirParameter, HirProgram, HirTypeDef};
    use axle_hir::stmt::HirBlock;

    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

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
    fn program_with_box_class() -> axle_hir::program::HirProgram {
        let mut program = HirProgram::default();
        while program.types.len() <= BOX_TY.index() {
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
    /// covered after routing through `flag_returned_value`.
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

    /// `fn f(b: Shared<Box>) : Shared<Box> { return b; }` — the returned
    /// `Shared` is incremented on the way out, so the caller co-owns it.
    #[test]
    fn test_return_borrowed_shared_param_is_clean() {
        let shared = HirType::HeapShared(Box::new(HirType::User(BOX_TY)));
        let read = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared.clone(),
            HirExprKind::Param(ParamId::new(0)),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(read)), sp());
        let mut f = borrow_fn(vec![ret], None);
        f.params[0].ty = shared.clone();
        f.return_type = shared;
        let mut errors = Vec::new();
        check_function(&program_with_box_class(), &f, &mut errors);
        assert!(
            !has_e0513(&errors),
            "a returned Shared param is co-owned; got {errors:?}"
        );
    }

    /// A handle that may be null is counted at the store like one that may not.
    #[test]
    fn test_store_of_a_borrowed_shared_param_is_clean_with_or_without_null() {
        for handle in ["Shared<Cell>", "(Shared<Cell> | null)"] {
            let source = format!(
                "class Cell {{ pub n : i32; Cell(n : i32) {{ self.n = n; }} }}
class Slot {{
    one : {handle};
    many : {handle}[];
    Slot(first : {handle}) {{ self.one = first; self.many = new {handle}[2]; }}
    pub fn put(mut self, next : {handle}) : void {{ self.one = next; self.many[1] = next; }}
}}
fn main() : i32 {{ return 0; }}
"
            );
            let (_, errors) = analyze_code_recovering(&source);
            assert!(!has_e0513(&errors), "{handle}: {errors:?}");
        }
    }

    /// `Shared<Box>` read of the borrow parameter `b` (id 0).
    fn read_shared_param() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapShared(Box::new(HirType::User(BOX_TY))),
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    /// `fn f(b: Shared<Box>) : Shared<Box> { <ternary over b> }`, the ternary
    /// returned or left as the body's tail.
    fn shared_ternary_fn(as_tail: bool) -> HirFunction {
        let shared = HirType::HeapShared(Box::new(HirType::User(BOX_TY)));
        let ternary = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            shared.clone(),
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(read_borrow_param()),
                then_expr: Box::new(read_shared_param()),
                else_expr: Box::new(read_shared_param()),
            }),
        );
        let mut f = if as_tail {
            borrow_fn(vec![], Some(ternary))
        } else {
            let ret = HirStmt::new(HirStmtKind::Return(Some(ternary)), sp());
            borrow_fn(vec![ret], None)
        };
        f.params[0].ty = shared.clone();
        f.return_type = shared;
        f
    }

    /// A counted handle chosen by a conditional is co-owned leaf by leaf, as a
    /// plain `return b;` is: `refcount_balance` raises every arm.
    #[test]
    fn test_return_shared_param_via_ternary_is_clean() {
        let mut errors = Vec::new();
        check_function(
            &program_with_box_class(),
            &shared_ternary_fn(false),
            &mut errors,
        );
        assert!(
            !has_e0513(&errors),
            "a returned conditional over Shared params is co-owned; got {errors:?}"
        );
    }

    #[test]
    fn test_return_shared_param_via_ternary_tail_is_clean() {
        let mut errors = Vec::new();
        check_function(
            &program_with_box_class(),
            &shared_ternary_fn(true),
            &mut errors,
        );
        assert!(
            !has_e0513(&errors),
            "a tail conditional over Shared params is co-owned; got {errors:?}"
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
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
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
            bytes: AccessBytes::default(),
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

    /// Lowers `source` and returns its E0513 diagnostics. The check is read
    /// in isolation: a fixture that the ownership flow refuses for another
    /// reason still answers the escape question.
    fn source_escapes(source: &str) -> Vec<SemanticError> {
        analyze_code_recovering(source)
            .1
            .into_iter()
            .filter(|e| e.code == ErrorCode::E0513)
            .collect()
    }

    /// Byte offset of the first `needle` in `source`, in the form a span reports.
    fn offset(source: &str, needle: &str) -> u32 {
        source
            .find(needle)
            .expect("the fixture contains the needle") as u32
    }

    const BOX_CLASS: &str = r#"class Box {
    pub(file) n : i32;
    Box(v : i32) { self.n = v; }
}
"#;

    /// The escape is reached through an `if` arm, so the walk must descend
    /// into the branch to see the `return`.
    #[test]
    fn test_borrow_escape_return_inside_an_if_arm_refused_at_the_borrow() {
        let source = format!(
            "{BOX_CLASS}fn pick(b : Box, c : bool) : Box {{\n    if (c) {{ return b; }}\n    return new Box(1);\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        let errors = source_escapes(&source);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].span.start(), offset(&source, "b; }"));
    }

    /// A `return` inside a loop body is an escape position like any other.
    #[test]
    fn test_borrow_escape_return_inside_a_for_body_refused_once() {
        let source = format!(
            "{BOX_CLASS}fn pick(b : Box) : Box {{\n    for (i of 0..2) {{\n        return b;\n    }}\n    return new Box(1);\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        assert_eq!(source_escapes(&source).len(), 1);
    }

    /// An alias created inside a loop body is tracked from that point, so its
    /// return inside the same body escapes.
    #[test]
    fn test_borrow_escape_alias_made_in_a_loop_body_and_returned_refused_once() {
        let source = format!(
            "{BOX_CLASS}fn pick(b : Box) : Box {{\n    for (i of 0..2) {{\n        let r = b;\n        if (i > 0) {{ return r; }}\n    }}\n    return new Box(1);\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        assert_eq!(source_escapes(&source).len(), 1);
    }

    /// `r = new Box(…)` gives the local a value it owns, which drops the alias,
    /// so returning it is not an escape of the borrow.
    #[test]
    fn test_borrow_escape_alias_overwritten_with_an_owned_value_is_clean() {
        let source = format!(
            "{BOX_CLASS}fn pick(b : Box) : Box {{\n    var r = b;\n    r = new Box(2);\n    return r;\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        assert!(source_escapes(&source).is_empty());
    }

    /// `own` moves the argument in, so returning it leaves nothing borrowed.
    #[test]
    fn test_borrow_escape_own_parameter_returned_through_an_alias_is_clean() {
        let source = format!(
            "{BOX_CLASS}fn pick(own b : Box) : Box {{\n    let r = b;\n    return r;\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        assert!(source_escapes(&source).is_empty());
    }

    /// A struct owning nothing is copied on return, so a borrowed one is not a
    /// reference the caller could outlive.
    #[test]
    fn test_borrow_escape_inert_struct_parameter_returned_is_clean() {
        let source = r#"struct Pt { pub x : i32; pub y : i32; }
fn same(p : Pt) : Pt {
    return p;
}
fn main() : i32 { return 0; }
"#;
        assert!(source_escapes(source).is_empty());
    }

    /// Returning an owning field of a borrowed receiver-like parameter is the
    /// getter shape, which the return position admits; only a store is refused.
    #[test]
    fn test_borrow_escape_owned_field_of_a_borrow_returned_is_clean() {
        let source = format!(
            "{BOX_CLASS}class Holder {{\n    pub(file) item : Box;\n    Holder(own it : Box) {{ self.item = it; }}\n}}\nfn get(h : Holder) : Box {{\n    return h.item;\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        assert!(source_escapes(&source).is_empty());
    }

    /// The alias is followed into a constructor's field store, the same door
    /// as storing the parameter directly.
    #[test]
    fn test_borrow_escape_alias_stored_into_a_constructor_field_refused_once() {
        let source = format!(
            "{BOX_CLASS}class Holder {{\n    pub(file) item : Box;\n    Holder(it : Box) {{\n        let r = it;\n        self.item = r;\n    }}\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        assert_eq!(source_escapes(&source).len(), 1);
    }

    /// Reading a scalar field out of a borrow copies the scalar; no reference
    /// leaves the call.
    #[test]
    fn test_borrow_escape_scalar_field_copied_out_of_an_alias_is_clean() {
        let source = format!(
            "{BOX_CLASS}fn peek(b : Box, c : bool) : i32 {{\n    let r = b;\n    if (c) {{ return r.n; }}\n    return 0;\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        assert!(source_escapes(&source).is_empty());
    }

    /// Classes and structs a borrow is put in, for the two tests below.
    const HOLDERS: &str = "struct Pair { b : Box; k : i32; }
enum Event { Of(Box), Counted(Shared<Box>), Empty }
class Keeper {
    pub e : Event;
    pub a : Box[1];
    pub t : (Box, i32);
    pub p : Pair;
    pub s : (Shared<Box>, i32);
    Keeper(own t : (Box, i32), own p : Pair, s : Shared<Box>) {
        self.t = t;
        self.p = own p;
        self.s = (s, 1);
        self.e = Event::Empty;
        self.a = [new Box(0)];
    }
";

    fn escapes_of_method(params: &str, body: &str) -> usize {
        let source = format!(
            "{BOX_CLASS}{HOLDERS}    fn run(mut self, {params}) : void {{ {body} }}\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        source_escapes(&source).len()
    }

    /// The holder releases what its literal was given, as it releases a field.
    #[test]
    fn test_borrow_escape_a_borrow_inside_a_stored_literal_is_refused() {
        let stored = [
            ("b : Box", "self.t = (b, 1);"),
            ("b : Box", "self.p = Pair { b: b, k: 1 };"),
            ("b : Box", "self.a = [b];"),
            ("b : Box", "self.e = Event::Of(b);"),
            ("b : Box", "let e = Event::Of(b); self.e = e;"),
            (
                "b : Box, c : bool",
                "self.t = c ? (new Box(1), 1) : (b, 1);",
            ),
            ("b : Box, c : bool", "self.t = (c ? b : new Box(1), 1);"),
            ("b : Box", "let t = (b, 1); self.t = t;"),
            (
                "b : Box, c : bool",
                "let r = c ? b : new Box(1); self.t = (r, 1);",
            ),
            ("mut t : (Box, i32), u : (Box, i32)", "t = u;"),
            ("mut t : (Box, i32), b : Box", "t = (b, 1);"),
            ("mut t : (Box, i32), u : (Box, i32)", "let v = u; t = v;"),
            (
                "mut t : (Box, i32), u : (Box, i32), c : bool",
                "t = c ? u : (new Box(1), 1);",
            ),
        ];
        for (params, body) in stored {
            assert_eq!(escapes_of_method(params, body), 1, "({params}) {body}");
        }
    }

    /// Nothing borrowed gains a second owner: a value made here or given for good, a
    /// counted handle, a number read out, and the caller's own part put back.
    #[test]
    fn test_borrow_escape_a_literal_holding_no_borrow_is_stored() {
        let stored = [
            ("b : Box", "self.t = (new Box(b.n), b.n);"),
            ("own b : Box", "self.t = (b, 1);"),
            ("own b : Box", "self.e = Event::Of(b);"),
            ("s : Shared<Box>", "self.s = (s, 2);"),
            ("s : Shared<Box>", "self.e = Event::Counted(s);"),
            ("mut t : (Box, i32)", "t = (new Box(1), 2);"),
            ("mut p : Pair", "p = Pair { b: p.b, k: 5 };"),
            (
                "mut t : (Box, i32), c : bool",
                "t = c ? t : (new Box(1), 1);",
            ),
            ("mut t : (i32, i32), u : (i32, i32)", "t = u;"),
            ("b : Box", "let t = (b, 1); println(\"${t.0.n}\");"),
        ];
        for (params, body) in stored {
            assert_eq!(escapes_of_method(params, body), 0, "({params}) {body}");
        }
    }

    /// A returned literal shows the borrow to the caller, who still owns it.
    #[test]
    fn test_borrow_escape_a_borrow_inside_a_returned_literal_is_clean() {
        let source = format!(
            "{BOX_CLASS}fn show(b : Box) : (Box, i32) {{\n    let t = (b, 1);\n    return t;\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        assert!(source_escapes(&source).is_empty());
    }

    /// A comparison of two borrows yields a bool, which carries no borrow.
    #[test]
    fn test_borrow_escape_comparison_of_two_borrows_is_clean() {
        let source = format!(
            "{BOX_CLASS}fn same(b : Box, c : Box) : bool {{\n    return b == c;\n}}\nfn main() : i32 {{ return 0; }}\n"
        );
        assert!(source_escapes(&source).is_empty());
    }
}
