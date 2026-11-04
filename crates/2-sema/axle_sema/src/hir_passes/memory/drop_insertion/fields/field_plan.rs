//! Whole-program eligibility for releasing the value a field store displaces.
//!
//! A field `(origin class, flattened index)` is eligible when the analysis
//! proves — conservatively, leaking on any doubt — that freeing the *old* value
//! at every `receiver.field = V` store can neither double-free nor dangle:
//! (1) its type is a single-owner owned heap slot whose release is a `FreeArray`,
//! a `DropObject` or a `FreeString` (refcounted `HeapShared` / `HeapWeak` slots
//! are excluded — their balance is `refcount_balance`'s); (2) `origin` is a
//! standalone class (no base, no subclass), so the key names one physical field
//! no base/derived view an upcast could alias through; (3) the value is never
//! aliased out anywhere in the program — into a binding, a return, another
//! aggregate / lvalue, or a move call argument; (4) every store into it moves in
//! a **unique owner** — a fresh allocation, a clean single-owner temp local, or a
//! hand-over call result ([`ReturnedStorage::caller_solely_owns`]) — never a bare
//! alias, a self-reference, or a call whose result the callee may still own.
//! Under 1–4 the field is the sole reference to every value it holds, so
//! `field_store` releases each displaced value and the container's destructor the
//! final one: disjoint, uniquely-owned allocations.
//!
//! A displaced **array** is the one place the proof stops short. It says the
//! buffer is single-owner, not that its slots are: a slot read can move an
//! element into another owned buffer (`bigger[i] = old[i]`), and no pass tracks
//! that move. So the reclaim of an array whose element cleanup would release a
//! moved element keeps its walk only when no slot of the field is read anywhere
//! in the program; otherwise it frees the buffer bare and abandons the elements.
//! That is a leak, and the alternative — releasing an element the new buffer
//! owns — is the double free this gate exists to prevent.
//!
//! `field_store` splices the release *before* the store it guards, so everything
//! `V` reads is read after the displaced value is gone. Condition 3 is what makes
//! that safe: a value never aliased out cannot be reached by `V`, so `V` cannot
//! read the storage just freed. Widening 3 turns a leak into a use-after-free —
//! the same edge `element_reclaim::movable_source` holds for a slot store, by
//! admitting a bare parameter and nothing else.
//!
//! Built once per program, before any body is rewritten: whether a field is
//! single-owner is asked of the stores the author wrote.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    ArrayElementCleanup, ElementOwnership, HirBlock, HirExpr, HirExprKind, HirLValue, HirProgram,
    HirStmt, HirStmtKind, HirType, HirTypeDef, SlotOwnership, TypeId,
};

use axle_hir_facts::ownership::reclaim::{clean_move_in_locals, ctor_alloc_args, is_safe_move_in};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use crate::hir_builder::synth_dtor::field_cleanup::{owned_field_cleanup, FieldCleanup};
use crate::hir_builder::synth_dtor::owned_string_fields::owned_string_fields;
use crate::hir_builder::synth_dtor::shared_slots::fields_with_shared_slots;
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::FieldElementOwners;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
    CalleeReturns, TraitDispatch,
};
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

/// The release a displaced value of an eligible field gets — the cleanup the
/// destructor emits for the same field, addressed at the store's own receiver.
pub(super) struct FieldRelease {
    pub(super) ty: HirType,
    pub(super) cleanup: FieldCleanup,
}

/// The eligible fields, keyed by `(origin class, flattened field index)` — the
/// `HirLValue::Field` / `HirFieldExpr` coordinates.
#[derive(Default)]
pub(in super::super) struct FieldPlan {
    eligible: HashMap<(TypeId, u32), FieldRelease>,
}

impl FieldPlan {
    /// The release for a store into `(origin, index)`, or `None` when the field
    /// is not eligible.
    pub(super) fn lookup(&self, origin: TypeId, index: u32) -> Option<&FieldRelease> {
        self.eligible.get(&(origin, index))
    }

    /// Solve eligibility across the whole program, given what each callee
    /// leaves its caller holding.
    pub(in super::super) fn build(
        program: &HirProgram,
        ownership: &OwnershipFacts,
        returns_owned_fresh: &[ReturnedStorage],
        dispatch: &TraitDispatch,
    ) -> Self {
        let dtor_classes = program.destructor_classes();
        // A `dyn Trait[]` field's slots are released by the same run-time
        // dispatch the synthesised destructor emits, so the element type must
        // be read with the program's trait set in hand.
        let trait_ids: HashSet<TypeId> = program
            .types
            .iter()
            .filter(|(_, def)| matches!(def, HirTypeDef::Trait { .. }))
            .map(|(id, _)| *id)
            .collect();
        // A `string` field's type does not say whether the slot holds an
        // allocation or a literal, so the same whole-program fact the
        // destructor reads answers it here — nothing else can.
        let owned_strings = owned_string_fields(program);
        let shared_slots = fields_with_shared_slots(program, ownership);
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
        for f in program.iter_user_functions() {
            let clean = clean_move_in_locals(f, ownership);
            let mut d = FieldDisqualifier {
                callees: CalleeReturns {
                    facts: ownership,
                    proven: returns_owned_fresh,
                    dispatch,
                },
                clean: &clean,
                disqualified: &mut disqualified,
                stored: &mut stored,
            };
            walk_hir_function(&mut d, f);
        }

        // Finalise: a stored, non-disqualified field of a standalone class
        // whose type classifies to a single-owner free.
        let mut eligible = HashMap::new();
        // The eligible fields whose release would walk their element slots.
        let mut owned_element_fields: HashSet<(TypeId, u32)> = HashSet::new();
        for key @ (origin, index) in stored {
            if disqualified.contains(&key) {
                continue;
            }
            let standalone =
                base_of.get(&origin).copied().flatten().is_none() && !is_a_base.contains(&origin);
            if !standalone {
                continue;
            }
            let Some(ty) = program
                .type_def(origin)
                .declared_fields()
                .get(index as usize)
                .map(|f| f.ty.clone())
            else {
                continue;
            };
            let elements = ElementOwnership {
                strings: string_elem_ownership(program, origin, index),
                objects: if shared_slots.contains(&key) {
                    SlotOwnership::Borrowed
                } else {
                    SlotOwnership::Owned
                },
            };
            let owns_string = owned_strings.contains(&key);
            let Some(cleanup) = owned_field_cleanup(
                &ty,
                &dtor_classes,
                &trait_ids,
                &program.types,
                &program.stdlib_handle_classes,
                elements,
                owns_string,
            ) else {
                continue;
            };
            if !is_field_single_owner_free(&cleanup) {
                continue;
            }
            if matches!(&cleanup, FieldCleanup::FreeArray(elem) if elem.releases_a_moved_element())
            {
                owned_element_fields.insert(key);
            }
            eligible.insert(key, FieldRelease { ty, cleanup });
        }
        let mut plan = FieldPlan { eligible };
        plan.free_bare_where_elements_moved(
            program,
            ownership,
            returns_owned_fresh,
            dispatch,
            &owned_element_fields,
        );
        plan
    }

    /// Free the buffer only for each owned-element field whose slots may have
    /// moved out, keeping the walk where nothing ever reads them.
    ///
    /// A displaced buffer is released mid-scope, after the grow idiom
    /// `bigger[i] = old[i]` may have moved every slot into the replacement. No
    /// pass tracks a move at element granularity, so walking those slots would
    /// free what the new buffer owns; only a field whose slots nothing reads
    /// proves no move happened. Every other field abandons its elements — a
    /// leak, never a second release.
    fn free_bare_where_elements_moved(
        &mut self,
        program: &HirProgram,
        ownership: &OwnershipFacts,
        returns_fresh: &[ReturnedStorage],
        dispatch: &TraitDispatch,
        fields: &HashSet<(TypeId, u32)>,
    ) {
        let never_read =
            FieldElementOwners::never_read(program, ownership, returns_fresh, dispatch, fields);
        for (origin, index) in fields {
            if never_read.owns_field(*origin, *index) {
                continue;
            }
            if let Some(release) = self.eligible.get_mut(&(*origin, *index)) {
                release.cleanup = FieldCleanup::FreeArray(ArrayElementCleanup::None);
            }
        }
    }

    /// A plan admitting exactly `(origin, index)`, for a walker test that
    /// needs a field the whole-program solve would have proven.
    #[cfg(test)]
    pub(super) fn admitting(origin: TypeId, index: u32, release: FieldRelease) -> Self {
        FieldPlan {
            eligible: HashMap::from([((origin, index), release)]),
        }
    }
}

/// `true` for the field cleanup shapes whose release frees a single-owner
/// allocation outright — the ones safe to run on a displaced value. A
/// refcounted `RefcountDec` / `WeakDec` is excluded: overwriting the slot
/// should decrement, but that coordination is left to `refcount_balance`.
///
/// `FreeString` belongs here for the same reason the other two do, and only
/// because the shape reached it: the field is on the `owned_string_fields`
/// set, which admits a field solely when **every** store into it program-wide
/// writes a fresh producer, a sole-use temp holding one, or a sole-use read of
/// an `own` parameter. `NestedValue` is
/// excluded on the opposite ground — it frees nothing, it runs a teardown over
/// storage laid out inside the object, and that storage is not displaced by a
/// store, it is overwritten by it.
fn is_field_single_owner_free(cleanup: &FieldCleanup) -> bool {
    matches!(
        cleanup,
        FieldCleanup::FreeArray(_) | FieldCleanup::DropObject(_) | FieldCleanup::FreeString
    )
}

/// Whether a `string[]` field owns its elements (stamped at instantiation).
fn string_elem_ownership(program: &HirProgram, origin: TypeId, index: u32) -> SlotOwnership {
    if program.owned_string_array_fields.contains(&(origin, index)) {
        SlotOwnership::Owned
    } else {
        SlotOwnership::Borrowed
    }
}

/// Peel `Cast` wrappers to a bare field access, yielding its `(origin, index)`
/// key when the expression is a whole-field read.
fn field_key(expr: &HirExpr) -> Option<(TypeId, u32)> {
    if let HirExprKind::Cast(c) = &expr.kind {
        return field_key(&c.expr);
    }
    if let HirExprKind::Field(fe) | HirExprKind::SafeField(fe) = &expr.kind {
        return Some((fe.origin, fe.index));
    }
    None
}

/// The whole-program disqualifier: records every field that is stored into,
/// and disqualifies a field whose value is aliased-out or whose store moves
/// in a non-unique value.
struct FieldDisqualifier<'a> {
    /// What a call hands the caller, and the callee conventions behind it.
    callees: CalleeReturns<'a>,
    clean: &'a HashSet<u32>,
    disqualified: &'a mut HashSet<(TypeId, u32)>,
    stored: &'a mut HashSet<(TypeId, u32)>,
}

impl FieldDisqualifier<'_> {
    /// `true` when storing `value` into the field moves in a value nothing
    /// else owns: what `is_safe_move_in` accepts, plus a call whose callee
    /// hands its result over — the shape a helper that *builds* a field's
    /// value takes.
    fn moves_in_unique_owner(&self, value: &HirExpr) -> bool {
        if is_safe_move_in(value, self.clean) {
            return true;
        }
        let HirExprKind::Call(call) = &value.kind else {
            return false;
        };
        self.callees.hands_over(&call.target)
    }

    /// A field whose whole value escapes to `expr` (peeling casts) — an
    /// alias the release must not free out from under.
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
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.disqualify_escaping(e);
        }
        // `let b = x.f` — b aliases the field's buffer.
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = decl.init.as_ref() {
                self.disqualify_escaping(init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(a) = &expr.kind {
            if let HirLValue::Field { origin, index, .. } = &a.target {
                let key = (*origin, *index);
                self.stored.insert(key);
                // A store whose value is not a unique fresh owner, or that
                // reads the field itself, disqualifies it. The tier is not a
                // concern: the field's `FreeArray` cleanup reads the buffer
                // header at runtime and dispatches libc / `munmap` per value.
                if !self.moves_in_unique_owner(&a.value) {
                    self.disqualified.insert(key);
                }
            }
            // A field value moved into ANY target — a longer-lived place or a
            // plain local — is aliased into that location, so the field can no
            // longer be released without dangling the alias.
            self.disqualify_escaping(&a.value);
        }
        if let HirExprKind::Compound(c) = &expr.kind {
            self.disqualify_escaping(&c.value);
        }
        if let HirExprKind::Call(call) = &expr.kind {
            for (i, arg) in call.args.iter().enumerate() {
                if self.callees.retains_arg(&call.target, i) {
                    self.disqualify_escaping(arg);
                }
            }
        }
        if let HirExprKind::StructInit(init) = &expr.kind {
            for fld in &init.fields {
                self.disqualify_escaping(&fld.value);
            }
        }
        if let HirExprKind::ArrayInit(elems) = &expr.kind {
            for el in elems {
                self.disqualify_escaping(el);
            }
        }
        if let HirExprKind::ArrayRepeat { value, .. } = &expr.kind {
            self.disqualify_escaping(value);
        }
        if let HirExprKind::EnumCtor { payload, .. } = &expr.kind {
            for p in payload {
                self.disqualify_escaping(p);
            }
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
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArraySize, FunctionId, HirAllocStrategy, HirAllocation, HirAssignExpr,
        HirCallExpr, HirCallTarget, HirField, HirFieldExpr, HirFunction, HirIndexExpr, HirNodeId,
        HirParameter, HirTypeDef, HirVariableDecl, LocalId, MethodId, ParamId, Visibility,
    };

    use super::*;
    use crate::hir_passes::memory::drop_insertion::program::returns_fresh;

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
    /// per-field cleanup is `FreeArray` (single-owner-free), the shape a
    /// displaced value is allowed to be released with.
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

    /// A fresh, uniquely-owned array allocation — a safe move-in value.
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
                    bytes: AccessBytes::default(),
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
        let dispatch = TraitDispatch::of(p);
        let fresh = returns_fresh::compute(p, &ownership, &dispatch);
        FieldPlan::build(p, &ownership, &fresh, &dispatch)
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
            "a store whose value is an opaque call is not a unique-owner move-in"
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
                ctor_fid: None,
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
        // belongs to `refcount_balance`, not the single-owner release. The
        // store's value is a fresh alloc (a safe move-in), so ONLY the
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
                ctor_fid: None,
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

    fn string_array_ty() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::String),
        }
    }

    /// A standalone class whose one field is an element-owning `string[]` —
    /// the shape a monomorphised `T[] → string[]` field carries.
    fn string_array_field_class(p: &mut HirProgram, name: &str) -> TypeId {
        let class = p.push_type(HirTypeDef::Class {
            name: name.to_string(),
            base: None,
            traits: Vec::new(),
            fields: vec![HirField {
                name: "items".to_string(),
                ty: string_array_ty(),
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
        p.owned_string_array_fields.insert((class, 0));
        class
    }

    fn fresh_string_array() -> HirExpr {
        expr(string_array_ty(), HirExprKind::ArrayInit(Vec::new()))
    }

    fn string_field_read(class: TypeId) -> HirExpr {
        expr(
            string_array_ty(),
            HirExprKind::Field(HirFieldExpr::new(Box::new(receiver()), 0, class)),
        )
    }

    /// `let k : string = self.items[0];` — a slot read, which may have moved an
    /// element out of the field's buffer.
    fn element_read_decl(class: TypeId) -> HirStmt {
        let read = expr(
            HirType::String,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(string_field_read(class)),
                idx: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(0))),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
        );
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(9),
                name: "k".to_string(),
                ty: HirType::String,
                init: Some(read),
                mutability: Mutability::Immutable,
            }),
            sp(),
        )
    }

    /// A displaced buffer whose slots the program reads may have had its
    /// elements moved into the buffer that replaces it, so the reclaim frees the
    /// buffer and abandons the elements.
    #[test]
    fn test_field_plan_displaced_string_buffer_read_slots_frees_the_buffer_only() {
        let mut p = HirProgram::new();
        let class = string_array_field_class(&mut p, "Bag");
        p.push_function(fn_with_body(
            "grow",
            vec![
                store_stmt(class, fresh_string_array()),
                element_read_decl(class),
                store_stmt(class, fresh_string_array()),
            ],
        ));
        let plan = solve(&p);
        let release = plan
            .lookup(class, 0)
            .expect("the field is still single-owner: only its elements moved");
        match &release.cleanup {
            FieldCleanup::FreeArray(ArrayElementCleanup::None) => {}
            other => panic!("a read slot may have moved out; expected a bare free, got {other:?}"),
        }
    }

    /// A field whose slots nothing reads cannot have moved an element out, so
    /// the reclaim keeps the element walk it has always had.
    #[test]
    fn test_field_plan_displaced_string_buffer_unread_slots_keeps_the_walk() {
        let mut p = HirProgram::new();
        let class = string_array_field_class(&mut p, "Bag");
        p.push_function(fn_with_body(
            "replace",
            vec![
                store_stmt(class, fresh_string_array()),
                store_stmt(class, fresh_string_array()),
            ],
        ));
        let plan = solve(&p);
        let release = plan.lookup(class, 0).expect("the field is eligible");
        match &release.cleanup {
            FieldCleanup::FreeArray(ArrayElementCleanup::FreeString) => {}
            other => panic!("no slot is read, so the walk stays; got {other:?}"),
        }
    }
}
