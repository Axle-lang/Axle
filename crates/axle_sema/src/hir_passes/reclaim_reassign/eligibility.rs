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
//!    allocation, or a local proven to be a clean single-owner temp
//!    ([`clean_move_in_locals`]) — never a bare alias, a self-reference, or
//!    an opaque call result.
//!
//! Under 1–4 the field is the sole reference to every value it holds, so
//! the reclaim (run before `drop_insertion`, which frees the *final* value)
//! releases a disjoint, uniquely-owned allocation.

use std::collections::{HashMap, HashSet};

use crate::hir_builder::synth_dtor::field_cleanup::{owned_field_cleanup, FieldCleanup};
use crate::hir_shared::ownership_facts::OwnershipFacts;
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue, HirProgram, HirStmt,
    HirStmtKind, HirType, LocalId, StringElemOwnership, TypeId,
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
            if !is_single_owner_free(&cleanup) {
                continue;
            }
            eligible.insert(key, FieldReclaim { ty, cleanup });
        }
        FieldPlan { eligible }
    }
}

/// `true` for the cleanup shapes whose release frees a single-owner
/// allocation outright — the ones safe to run on a superseded value. A
/// refcounted `RefcountDec` / `WeakDec` is excluded: overwriting the slot
/// should decrement, but that coordination is left to `refcount_balance`.
fn is_single_owner_free(cleanup: &FieldCleanup) -> bool {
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

/// `true` when `expr` produces a fresh, singly-owned heap value — the safe
/// right-hand side of a move-in store. A call result (no owned-array
/// producer analysis exists) and a bare read are excluded.
fn is_fresh_owned_alloc(expr: &HirExpr) -> bool {
    matches!(
        expr.kind,
        HirExprKind::HeapAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::StructInit(_)
    )
}

/// `true` when storing `value` into an owned field moves in a unique owner:
/// a fresh allocation, or a clean single-owner temp local.
fn is_safe_move_in(value: &HirExpr, clean: &HashSet<u32>) -> bool {
    match &value.kind {
        HirExprKind::Local(LocalId(id)) => clean.contains(id),
        _ => is_fresh_owned_alloc(value),
    }
}

/// `true` when passing a candidate as argument `i` of `target` moves it out
/// (an `own` parameter, or an unresolved / method callee that may retain
/// it) — the same policy `ffi_string_ownership` applies. A resolved borrow
/// argument does not move.
fn arg_is_moved(ownership: &OwnershipFacts, target: &axle_hir::HirCallTarget, i: usize) -> bool {
    matches!(target, axle_hir::HirCallTarget::Method { .. }) || ownership.retains_arg(target, i)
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

/// Locals that are clean single-owner move-in temps: a single fresh
/// allocation definition, never reassigned, and read only as call arguments
/// or moved (once) into a field / index / deref. Anything else — a
/// `let a = b` alias, a return, an aggregate operand, an `own`-arg move-out
/// — disqualifies the local (it is not the sole owner of its value).
pub(super) fn clean_move_in_locals(f: &HirFunction, ownership: &OwnershipFacts) -> HashSet<u32> {
    // Single fresh-alloc definitions.
    let mut def_alloc: HashMap<u32, bool> = HashMap::new();
    let mut multi_def: HashSet<u32> = HashSet::new();
    // Locals in a disqualifying (aliasing / escaping) position.
    let mut bad: HashSet<u32> = HashSet::new();
    // Count of moves into a container slot (a second move shares the value).
    let mut moved_in: HashMap<u32, u32> = HashMap::new();

    struct Collect<'a> {
        ownership: &'a OwnershipFacts,
        def_alloc: &'a mut HashMap<u32, bool>,
        multi_def: &'a mut HashSet<u32>,
        bad: &'a mut HashSet<u32>,
        moved_in: &'a mut HashMap<u32, u32>,
    }
    impl Collect<'_> {
        fn note_def(&mut self, local: u32, init: Option<&HirExpr>) {
            if self.def_alloc.contains_key(&local) {
                self.multi_def.insert(local);
            }
            self.def_alloc
                .insert(local, init.is_some_and(is_fresh_owned_alloc));
        }
    }
    impl HirVisit for Collect<'_> {
        fn visit_block(&mut self, block: &HirBlock) {
            if let Some(tail) = block.result.as_ref() {
                if let HirExprKind::Local(LocalId(id)) = tail.kind {
                    self.bad.insert(id);
                }
            }
            walk_hir_block(self, block);
        }
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            match &stmt.kind {
                HirStmtKind::VariableDecl(decl) => {
                    self.note_def(decl.local.0, decl.init.as_ref());
                    // `let a = b` — a aliases b's buffer.
                    if let Some(HirExprKind::Local(LocalId(id))) =
                        decl.init.as_ref().map(|e| &e.kind)
                    {
                        self.bad.insert(*id);
                    }
                }
                HirStmtKind::Return(Some(e)) => {
                    if let HirExprKind::Local(LocalId(id)) = e.kind {
                        self.bad.insert(id);
                    }
                }
                _ => {}
            }
            walk_hir_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &HirExpr) {
            // A reassignment `b = …` gives b a second definition.
            if let Some(LocalId(id)) = expr.lvalue_write_target().and_then(HirLValue::as_local) {
                self.multi_def.insert(id);
            }
            match &expr.kind {
                HirExprKind::Assign(a) => match &a.target {
                    // Move into a container slot — allowed once.
                    HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_) => {
                        if let HirExprKind::Local(LocalId(id)) = a.value.kind {
                            *self.moved_in.entry(id).or_insert(0) += 1;
                        }
                    }
                    // `a = b` between locals/params — a competing alias.
                    HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {
                        if let HirExprKind::Local(LocalId(id)) = a.value.kind {
                            self.bad.insert(id);
                        }
                    }
                },
                HirExprKind::Call(call) => {
                    for (i, arg) in call.args.iter().enumerate() {
                        if let HirExprKind::Local(LocalId(id)) = arg.kind {
                            if arg_is_moved(self.ownership, &call.target, i) {
                                self.bad.insert(id);
                            }
                        }
                    }
                }
                HirExprKind::StructInit(init) => {
                    for fld in &init.fields {
                        if let HirExprKind::Local(LocalId(id)) = fld.value.kind {
                            self.bad.insert(id);
                        }
                    }
                }
                HirExprKind::ArrayInit(elems) => {
                    for el in elems {
                        if let HirExprKind::Local(LocalId(id)) = el.kind {
                            self.bad.insert(id);
                        }
                    }
                }
                HirExprKind::ArrayRepeat { value, .. } => {
                    if let HirExprKind::Local(LocalId(id)) = value.kind {
                        self.bad.insert(id);
                    }
                }
                HirExprKind::EnumCtor { payload, .. } => {
                    for p in payload {
                        if let HirExprKind::Local(LocalId(id)) = p.kind {
                            self.bad.insert(id);
                        }
                    }
                }
                _ => {}
            }
            walk_hir_expr(self, expr);
        }
    }

    let mut c = Collect {
        ownership,
        def_alloc: &mut def_alloc,
        multi_def: &mut multi_def,
        bad: &mut bad,
        moved_in: &mut moved_in,
    };
    walk_hir_function(&mut c, f);

    def_alloc
        .iter()
        .filter(|(id, is_alloc)| {
            **is_alloc
                && !multi_def.contains(id)
                && !bad.contains(id)
                && moved_in.get(id).copied().unwrap_or(0) <= 1
        })
        .map(|(id, _)| *id)
        .collect()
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
                    // local), disqualifies it.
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
        walk_hir_expr(self, expr);
    }
}
