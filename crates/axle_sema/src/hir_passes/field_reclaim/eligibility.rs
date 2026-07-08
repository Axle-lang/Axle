//! Whole-program eligibility for owned-field reassignment reclaim.
//!
//! A field `(origin class, flattened index)` is reclaim-eligible when the
//! analysis proves — conservatively, dropping to "not eligible" (leak) on
//! any doubt — that freeing the *old* value at every `receiver.field = V`
//! store can neither double-free nor dangle:
//!
//! 1. its type is a single-owner owned heap slot whose release is a
//!    `FreeArray` or `DropObject` (refcounted `HeapShared`/`HeapWeak`
//!    slots are excluded — their balance is `refcount_balance`'s);
//! 2. `origin` is a standalone class (no base, no subclass), so the
//!    `(origin, index)` key names one physical field with no base/derived
//!    view that an upcast could alias through;
//! 3. the field's value is never *aliased-out* anywhere in the program —
//!    never read into a binding, a return, another aggregate/lvalue, or a
//!    move (`own`/unresolved) call argument;
//! 4. every store into it moves in a **unique fresh owner** — a fresh
//!    allocation, or a clean single-owner temp local — never a bare alias,
//!    a self-reference, or an opaque call result.
//!
//! Under 1–4 the field is the sole reference to every value it holds, so
//! the reclaim (run before `drop_insertion`, which frees the *final* value)
//! releases a disjoint, uniquely-owned allocation.

use std::collections::{HashMap, HashSet};

use crate::hir_builder::synth_dtor::field_cleanup::{owned_field_cleanup, FieldCleanup};
use crate::hir_shared::ownership_facts::OwnershipFacts;
use crate::hir_shared::reclaim_facts::{
    arg_is_moved, clean_move_in_locals, ctor_alloc_args, is_safe_move_in,
};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunctionKind, HirLValue, HirProgram, HirStmt, HirStmtKind,
    HirType, StringElemOwnership, TypeId,
};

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
        let dtor_classes = destructor_classes(program);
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
            let Some(cleanup) = owned_field_cleanup(&ty, &dtor_classes, string_elems) else {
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
fn is_field_single_owner_free(cleanup: &FieldCleanup) -> bool {
    matches!(
        cleanup,
        FieldCleanup::FreeArray(_) | FieldCleanup::DropObject(_)
    )
}

/// Classes that own a destructor after `synth_dtor` — the `has_dtor` set
/// `owned_field_cleanup` reads to pick per-element / object cleanup.
fn destructor_classes(program: &HirProgram) -> HashSet<TypeId> {
    program
        .functions
        .iter()
        .filter_map(|f| match f.kind {
            HirFunctionKind::Destructor { class, .. } => Some(class),
            _ => None,
        })
        .collect()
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
    clean: &'a HashSet<u32>,
    disqualified: &'a mut HashSet<(TypeId, u32)>,
    stored: &'a mut HashSet<(TypeId, u32)>,
}

impl FieldDisqualifier<'_> {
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
                    if !is_safe_move_in(&a.value, self.clean) {
                        self.disqualified.insert(key);
                    }
                }
                // A field value moved into any escaping lvalue is aliased
                // into that location.
                if matches!(
                    a.target,
                    HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_)
                ) {
                    self.disqualify_escaping(&a.value);
                }
            }
            HirExprKind::Compound(c) => {
                if matches!(
                    c.target,
                    HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_)
                ) {
                    self.disqualify_escaping(&c.value);
                }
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
