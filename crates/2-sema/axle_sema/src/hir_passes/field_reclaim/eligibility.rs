//! Whole-program eligibility for owned-field reassignment reclaim.
//!
//! A field `(origin class, flattened index)` is reclaim-eligible when the
//! analysis proves — conservatively, dropping to "not eligible" (leak) on
//! any doubt — that freeing the *old* value at every `receiver.field = V`
//! store can neither double-free nor dangle:
//!
//! 1. its type is a single-owner owned heap slot whose release is a
//!    `FreeArray`, a `DropObject` or a `FreeString` (refcounted
//!    `HeapShared`/`HeapWeak` slots are excluded — their balance is
//!    `refcount_balance`'s);
//! 2. `origin` is a standalone class (no base, no subclass), so the
//!    `(origin, index)` key names one physical field with no base/derived
//!    view that an upcast could alias through;
//! 3. the field's value is never *aliased-out* anywhere in the program —
//!    never read into a binding, a return, another aggregate/lvalue, or a
//!    move (`own`/unresolved) call argument;
//! 4. every store into it moves in a **unique owner** — a fresh allocation,
//!    a clean single-owner temp local, or the result of a call whose callee
//!    hands it over ([`ReturnedStorage::caller_solely_owns`]) — never a bare
//!    alias, a self-reference, or a call whose result may be one the callee
//!    still owns.
//!
//! Under 1–4 the field is the sole reference to every value it holds, so
//! the reclaim (run before `drop_insertion`, which frees the *final* value)
//! releases a disjoint, uniquely-owned allocation.

use std::collections::{HashMap, HashSet};

use crate::hir_builder::synth_dtor::field_cleanup::{owned_field_cleanup, FieldCleanup};
use crate::hir_builder::synth_dtor::owned_string_fields::owned_string_fields;
use crate::hir_passes::drop_insertion::returns_fresh::{self, ReturnedStorage};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind, HirType,
    StringElemOwnership, TypeId,
};
use axle_hir_facts::ownership::reclaim::{
    arg_is_moved, clean_move_in_locals, ctor_alloc_args, is_safe_move_in,
};
use axle_hir_facts::ownership::retention::OwnershipFacts;

/// The per-field cleanup shape a reclaim reuses (the same the destructor
/// emits), addressed at the store's own receiver at emission time.
pub(super) struct FieldReclaim {
    pub(super) ty: HirType,
    pub(super) cleanup: FieldCleanup,
}

/// The set of reclaim-eligible fields, keyed by `(origin class, flattened
/// field index)` — the `HirLValue::Field` / `HirFieldExpr` coordinates.
pub(super) struct FieldPlan {
    eligible: HashMap<(TypeId, u32), FieldReclaim>,
}

impl FieldPlan {
    pub(super) fn is_empty(&self) -> bool {
        self.eligible.is_empty()
    }

    /// The reclaim shape for a store into `(origin, index)`, or `None` when
    /// the field is not eligible.
    pub(super) fn lookup(&self, origin: TypeId, index: u32) -> Option<&FieldReclaim> {
        self.eligible.get(&(origin, index))
    }

    /// Solve eligibility across the whole program.
    pub(super) fn build(program: &HirProgram, ownership: &OwnershipFacts) -> Self {
        // What each callee leaves its caller holding. A store of a call
        // result is a unique move-in exactly when the callee hands the
        // result over — the same verdict `drop_insertion` registers the
        // scope-exit release on, computed here because this transform runs
        // before it.
        let returns_owned_fresh = returns_fresh::compute(program, ownership);
        let dtor_classes = destructor_classes(program);
        // A `string` field's type does not say whether the slot holds an
        // allocation or a literal, so the same whole-program fact the
        // destructor reads answers it here — nothing else can, and without it
        // every `string` field fell through `owns_string: false` and no rebind
        // ever released the buffer it replaced.
        let owned_strings = owned_string_fields(program);
        let base_of: HashMap<TypeId, Option<TypeId>> = program
            .types
            .iter()
            .map(|(id, _)| (*id, program.class_base(*id)))
            .collect();
        let is_a_base: HashSet<TypeId> = base_of.values().flatten().copied().collect();

        // Whole-program accumulation: a field disqualified in ANY function
        // stays disqualified; a field stored in ANY function is a candidate.
        let mut disqualified: HashSet<(TypeId, u32)> = HashSet::new();
        let mut stored: HashSet<(TypeId, u32)> = HashSet::new();
        for f in &program.functions {
            if f.is_native {
                continue;
            }
            let clean = clean_move_in_locals(f, ownership);
            let mut d = FieldDisqualifier {
                ownership,
                returns_owned_fresh: &returns_owned_fresh,
                clean: &clean,
                disqualified: &mut disqualified,
                stored: &mut stored,
            };
            walk_hir_function(&mut d, f);
        }

        // Finalise: a stored, non-disqualified field of a standalone class
        // whose type classifies to `FreeArray` / `DropObject`.
        let mut eligible = HashMap::new();
        for key @ (origin, index) in stored {
            if disqualified.contains(&key) {
                continue;
            }
            let standalone =
                base_of.get(&origin).copied().flatten().is_none() && !is_a_base.contains(&origin);
            if !standalone {
                continue;
            }
            let Some(ty) = field_type(program, origin, index) else {
                continue;
            };
            let string_elems = string_elem_ownership(program, origin, index);
            let owns_string = owned_strings.contains(&key);
            let Some(cleanup) = owned_field_cleanup(&ty, &dtor_classes, string_elems, owns_string)
            else {
                continue;
            };
            if !is_field_single_owner_free(&cleanup) {
                continue;
            }
            eligible.insert(key, FieldReclaim { ty, cleanup });
        }
        FieldPlan { eligible }
    }
}

/// `true` for the field cleanup shapes whose release frees a single-owner
/// allocation outright — the ones safe to run on a superseded value. A
/// refcounted `RefcountDec` / `WeakDec` is excluded: overwriting the slot
/// should decrement, but that coordination is left to `refcount_balance`.
///
/// `FreeString` belongs here for the same reason the other two do, and only
/// because the shape reached it: the field is on the `owned_string_fields`
/// set, which admits a field solely when **every** store into it program-wide
/// writes a fresh producer or a sole-use temp holding one. `NestedValue` is
/// excluded on the opposite ground — it frees nothing, it runs a teardown over
/// storage laid out inside the object, and that storage is not superseded by a
/// store, it is overwritten by it.
fn is_field_single_owner_free(cleanup: &FieldCleanup) -> bool {
    matches!(
        cleanup,
        FieldCleanup::FreeArray(_) | FieldCleanup::DropObject(_) | FieldCleanup::FreeString
    )
}

/// Classes that own a destructor after `synth_dtor` — the `has_dtor` set
/// `owned_field_cleanup` reads to pick per-element / object cleanup. The
/// shared [`HirProgram::destructor_classes`] derivation.
fn destructor_classes(program: &HirProgram) -> HashSet<TypeId> {
    program.destructor_classes()
}

/// The type of the flattened field `index` on `origin`, if `origin` is an
/// aggregate with that many fields.
fn field_type(program: &HirProgram, origin: TypeId, index: u32) -> Option<HirType> {
    type_fields(program, origin).and_then(|fields| fields.get(index as usize).map(|f| f.ty.clone()))
}

/// The flattened field list of an aggregate type-def, or `None` for a
/// non-aggregate.
fn type_fields(program: &HirProgram, id: TypeId) -> Option<&[axle_hir::HirField]> {
    use axle_hir::HirTypeDef;
    match program.type_def(id) {
        HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. }
        | HirTypeDef::Struct { fields, .. } => Some(fields),
        _ => None,
    }
}

/// Whether a `string[]` field owns its elements (stamped at instantiation).
fn string_elem_ownership(program: &HirProgram, origin: TypeId, index: u32) -> StringElemOwnership {
    if program.owned_string_array_fields.contains(&(origin, index)) {
        StringElemOwnership::Owned
    } else {
        StringElemOwnership::Borrowed
    }
}

/// Peel `Cast` wrappers to a bare field access, yielding its `(origin,
/// index)` key when the expression is a whole-field read.
fn field_key(expr: &HirExpr) -> Option<(TypeId, u32)> {
    match &expr.kind {
        HirExprKind::Field(fe) | HirExprKind::SafeField(fe) => Some((fe.origin, fe.index)),
        HirExprKind::Cast(c) => field_key(&c.expr),
        _ => None,
    }
}

/// The whole-program disqualifier: records every field that is stored into,
/// and disqualifies a field whose value is aliased-out or whose store moves
/// in a non-unique value.
struct FieldDisqualifier<'a> {
    ownership: &'a OwnershipFacts,
    /// Per-`FunctionId` verdict on what a call's result leaves its caller
    /// holding.
    returns_owned_fresh: &'a [ReturnedStorage],
    clean: &'a HashSet<u32>,
    disqualified: &'a mut HashSet<(TypeId, u32)>,
    stored: &'a mut HashSet<(TypeId, u32)>,
}

impl FieldDisqualifier<'_> {
    /// `true` when storing `value` into the field moves in a value nothing
    /// else owns: what `is_safe_move_in` accepts, plus a call whose callee
    /// hands its result over. Without the second half, a field re-bound from
    /// a helper that *builds* its value — the shape a parser's buffer field
    /// takes — leaked every superseded allocation.
    fn moves_in_unique_owner(&self, value: &HirExpr) -> bool {
        if is_safe_move_in(value, self.clean) {
            return true;
        }
        let HirExprKind::Call(call) = &value.kind else {
            return false;
        };
        self.ownership.resolve(&call.target).is_some_and(|fid| {
            self.returns_owned_fresh
                .get(fid as usize)
                .is_some_and(|s| s.caller_solely_owns())
        })
    }

    /// A field whose whole value escapes to `expr` (peeling casts) — an
    /// alias the reclaim must not free out from under.
    fn disqualify_escaping(&mut self, expr: &HirExpr) {
        if let Some(key) = field_key(expr) {
            self.disqualified.insert(key);
        }
    }
}

impl HirVisit for FieldDisqualifier<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = block.result.as_ref() {
            self.disqualify_escaping(tail);
        }
        walk_hir_block(self, block);
    }
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Return(Some(e)) => self.disqualify_escaping(e),
            // `let b = x.f` — b aliases the field's buffer.
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = decl.init.as_ref() {
                    self.disqualify_escaping(init);
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) => {
                if let HirLValue::Field { origin, index, .. } = &a.target {
                    let key = (*origin, *index);
                    self.stored.insert(key);
                    // A store whose RHS is not a unique fresh owner, or that
                    // reads the field itself (self-reference — the RHS is a
                    // field read or opaque call, never a fresh alloc / clean
                    // local), disqualifies it. The tier is not a concern here:
                    // the field's `FreeArray` cleanup reads the buffer header
                    // at runtime and dispatches libc/`munmap` per value, so a
                    // huge (mmap) reassignment is reclaimed correctly.
                    if !self.moves_in_unique_owner(&a.value) {
                        self.disqualified.insert(key);
                    }
                }
                // A field value moved into ANY target is aliased into that
                // location — regardless of whether the target is a
                // longer-lived lvalue (`obj.f = self.buf`) or a plain local /
                // param (`local = self.buf`). The local case aliases the
                // buffer exactly as the field case does, so the field can no
                // longer be reclaimed without dangling the alias; gating this
                // on `Field`/`Index`/`Deref` targets left `local = self.buf`
                // uncovered (a use-after-free the sibling `drop_insertion`
                // reclaim already guards). The RHS carries no field read on a
                // non-aliasing store, so the unconditional call is a no-op
                // there.
                self.disqualify_escaping(&a.value);
            }
            HirExprKind::Compound(c) => {
                self.disqualify_escaping(&c.value);
            }
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    if arg_is_moved(self.ownership, &call.target, i) {
                        self.disqualify_escaping(arg);
                    }
                }
            }
            HirExprKind::StructInit(init) => {
                for fld in &init.fields {
                    self.disqualify_escaping(&fld.value);
                }
            }
            HirExprKind::ArrayInit(elems) => {
                for el in elems {
                    self.disqualify_escaping(el);
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => self.disqualify_escaping(value),
            HirExprKind::EnumCtor { payload, .. } => {
                for p in payload {
                    self.disqualify_escaping(p);
                }
            }
            _ => {}
        }
        // A field value moved into a constructor (`h.f = new C(h.f)`) is
        // retained by the new object — an aliasing position that disqualifies
        // the field, exactly like an aggregate operand.
        if let Some(args) = ctor_alloc_args(expr) {
            for a in args {
                self.disqualify_escaping(a);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArraySize, FunctionId, HirAllocStrategy, HirAllocation, HirAssignExpr, HirCallExpr,
        HirCallTarget, HirField, HirFieldExpr, HirFunction, HirNodeId, HirParameter, HirTypeDef,
        HirVariableDecl, LocalId, MethodId, ParamId, Visibility,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn node() -> HirNodeId {
        HirNodeId::new(0)
    }

    fn dyn_array_ty() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I32),
        }
    }

    /// A class with a single owned dynamic-array field `data: i32[]` — its
    /// per-field cleanup is `FreeArray` (single-owner-free), the shape the
    /// reclaim is allowed to run on a superseded value.
    fn array_field_class(p: &mut HirProgram, name: &str, base: Option<TypeId>) -> TypeId {
        p.push_type(HirTypeDef::Class {
            name: name.to_string(),
            base,
            traits: Vec::new(),
            fields: vec![HirField {
                name: "data".to_string(),
                ty: dyn_array_ty(),
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        })
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(node(), sp(), ty, kind)
    }

    /// A fresh, uniquely-owned array allocation — a safe move-in RHS.
    fn fresh_array() -> HirExpr {
        expr(dyn_array_ty(), HirExprKind::ArrayInit(Vec::new()))
    }

    /// The field store's receiver — a bare `self` parameter.
    fn receiver() -> HirExpr {
        expr(HirType::I32, HirExprKind::Param(ParamId::new(0)))
    }

    /// A whole-field read `self.data` — an alias-out position.
    fn field_read(class: TypeId) -> HirExpr {
        expr(
            dyn_array_ty(),
            HirExprKind::Field(HirFieldExpr::new(Box::new(receiver()), 0, class)),
        )
    }

    /// `self.data = <value>;`
    fn store_stmt(class: TypeId, value: HirExpr) -> HirStmt {
        let assign = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(receiver()),
                    index: 0,
                    origin: class,
                },
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    fn fn_with_body(name: &str, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: name.to_string(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "self".to_string(),
                ty: HirType::I32,
                ..HirParameter::default()
            }],
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    fn solve(p: &HirProgram) -> FieldPlan {
        let ownership = OwnershipFacts::build(p);
        FieldPlan::build(p, &ownership)
    }

    // ── The eligible baseline ───────────────────────────────────────

    #[test]
    fn test_field_plan_fresh_alloc_store_is_eligible() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        assert!(
            solve(&p).lookup(class, 0).is_some(),
            "a field only ever overwritten with a fresh unique owner, never aliased out, is eligible"
        );
    }

    #[test]
    fn test_field_plan_clean_temp_move_in_is_eligible() {
        // `let t = <fresh>; self.data = t;` — t is a clean single-owner temp
        // (one fresh-alloc definition, moved once into the field).
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "t".to_string(),
                ty: dyn_array_ty(),
                init: Some(fresh_array()),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let store = store_stmt(
            class,
            expr(dyn_array_ty(), HirExprKind::Local(LocalId::new(0))),
        );
        p.push_function(fn_with_body("grow", vec![decl, store]));
        assert!(
            solve(&p).lookup(class, 0).is_some(),
            "a clean single-owner temp moved into the field is a safe move-in — eligible"
        );
    }

    // ── The conservative-to-leak boundary (every doubt ⇒ NOT eligible) ─

    #[test]
    fn test_field_plan_alias_out_into_let_disqualifies() {
        // Monotone union: eligible-looking in `grow`, aliased out in `peek`;
        // disqualified in ANY function stays disqualified program-wide.
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let alias = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "b".to_string(),
                ty: dyn_array_ty(),
                init: Some(field_read(class)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        p.push_function(fn_with_body("peek", vec![alias]));
        assert!(
            solve(&p).lookup(class, 0).is_none(),
            "a field aliased out anywhere in the program stays disqualified (leak is safe, dangle is not)"
        );
    }

    #[test]
    fn test_field_plan_return_of_field_disqualifies() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let ret = HirStmt::new(HirStmtKind::Return(Some(field_read(class))), sp());
        p.push_function(fn_with_body("expose", vec![ret]));
        assert!(
            solve(&p).lookup(class, 0).is_none(),
            "returning the field aliases it out to the caller — not eligible"
        );
    }

    #[test]
    fn test_field_plan_opaque_call_rhs_disqualifies() {
        // `self.data = make()` — a call result is not a provably-fresh unique
        // owner, so the store is not a safe move-in.
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let call = expr(
            dyn_array_ty(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(9)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        p.push_function(fn_with_body("grow", vec![store_stmt(class, call)]));
        assert!(
            solve(&p).lookup(class, 0).is_none(),
            "a store whose RHS is an opaque call is not a unique-owner move-in"
        );
    }

    #[test]
    fn test_field_plan_field_passed_as_moved_arg_disqualifies() {
        // `sink.m(self.data)` — a method arg may retain the buffer
        // (`arg_is_moved` is conservatively true for a method target).
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let sink = array_field_class(&mut p, "Sink", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let call = expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Method {
                    class: sink,
                    method: MethodId::new(0),
                },
                args: vec![field_read(class)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        p.push_function(fn_with_body(
            "leak",
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
        ));
        assert!(
            solve(&p).lookup(class, 0).is_none(),
            "the field moved into a method argument may be retained — not eligible"
        );
    }

    #[test]
    fn test_field_plan_field_into_ctor_alloc_disqualifies() {
        // `new Wrapper(self.data)` — the constructed object may retain the
        // buffer (`ctor_alloc_args` treats every ctor arg as aliasing).
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let wrapper = array_field_class(&mut p, "Wrapper", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let alloc = expr(
            HirType::heap_owned_class(wrapper),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: wrapper,
                args: vec![field_read(class)],
                strategy: HirAllocStrategy::LibcMalloc,
                unwind: Default::default(),
            }),
        );
        p.push_function(fn_with_body(
            "wrap",
            vec![HirStmt::new(HirStmtKind::Expression(alloc), sp())],
        ));
        assert!(
            solve(&p).lookup(class, 0).is_none(),
            "a field moved into a constructor argument is retained — not eligible"
        );
    }

    // ── Structural gates (standalone keying, single-owner-free) ──────

    #[test]
    fn test_field_plan_subclass_field_not_standalone() {
        // A class WITH a base keys a field an upcast could alias through the
        // base view — never standalone-eligible (base/subclass keying).
        let mut p = HirProgram::new();
        let base = array_field_class(&mut p, "Base", None);
        let derived = array_field_class(&mut p, "Derived", Some(base));
        p.push_function(fn_with_body(
            "grow",
            vec![store_stmt(derived, fresh_array())],
        ));
        assert!(
            solve(&p).lookup(derived, 0).is_none(),
            "a derived class's field is not standalone"
        );
    }

    #[test]
    fn test_field_plan_base_class_field_not_standalone() {
        // A class that IS someone's base is likewise not standalone.
        let mut p = HirProgram::new();
        let base = array_field_class(&mut p, "Base", None);
        let _derived = array_field_class(&mut p, "Derived", Some(base));
        p.push_function(fn_with_body("grow", vec![store_stmt(base, fresh_array())]));
        assert!(
            solve(&p).lookup(base, 0).is_none(),
            "a class that is a base is not standalone — a derived view could alias the field"
        );
    }

    #[test]
    fn test_field_plan_refcounted_field_not_single_owner_free() {
        // A `Shared<T>` field's cleanup is `RefcountDec`, whose balance
        // belongs to `refcount_balance`, not the single-owner-free reclaim.
        // The store RHS is a fresh alloc (a safe move-in), so ONLY the
        // cleanup-shape gate can reject it.
        let mut p = HirProgram::new();
        let class = p.push_type(HirTypeDef::Class {
            name: "Node".to_string(),
            base: None,
            traits: Vec::new(),
            fields: vec![HirField {
                name: "next".to_string(),
                ty: HirType::HeapShared(Box::new(HirType::I32)),
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let fresh = expr(
            HirType::heap_owned_class(class),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: class,
                args: Vec::new(),
                strategy: HirAllocStrategy::LibcMalloc,
                unwind: Default::default(),
            }),
        );
        p.push_function(fn_with_body("set", vec![store_stmt(class, fresh)]));
        assert!(
            solve(&p).lookup(class, 0).is_none(),
            "a refcounted field is excluded — its balance is refcount_balance's"
        );
    }
}
