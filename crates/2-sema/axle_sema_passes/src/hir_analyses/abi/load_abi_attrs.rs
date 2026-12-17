//! Stamp the load `!nonnull` + `!dereferenceable` summary for every
//! field access (`HirFieldExpr.load_attrs`) and the load `!nonnull`
//! fact for every local binding (`HirLocal.load_nonnull`) in the
//! program.
//!
//! The rule mirrors the parameter-side `hir_analyses::param_abi_attrs`:
//! a field load whose materialised value is one of the owning /
//! borrowing pointer wrappers (`HeapOwned<T>` / `HeapShared<T>` /
//! `HeapWeak<T>` / `Borrow<T>` / `ArenaRef<T>`) is guaranteed non-null
//! by Axle's ownership system. Codegen reads `field.load_attrs.nonnull`
//! and attaches the `!nonnull` metadata to the LLVM load instruction
//! instruction. The predicate itself lives on [`HirType::is_nonnull_pointer`],
//! shared with the param side.
//!
//! # `!dereferenceable`
//!
//! When the loaded field is an `own` / `shared` / `borrow` / `arenaref`
//! of a user class (never `weak`, whose payload may already be freed),
//! the load addresses a live object of statically-known size. The class
//! id is stamped on `load_attrs.dereferenceable`; codegen projects the
//! `abi_size(N)` off its authoritative `TargetData` layout and attaches
//! `!dereferenceable(N)`. Keeping `N` in codegen (never carried from
//! sema) rules out a sema↔codegen drift on the size — an over-stated
//! `N` would be a UB speculative read. The eligibility mirrors the
//! parameter-side `attrs/param_attrs/dereferenceable.rs` gate exactly.
//!
//! `noundef` stays defaulted until the load site carries the witness
//! that attribute needs.
//!
//! # `SafeField` reads the declaration
//!
//! For `obj?.field` (`HirExprKind::SafeField`), `expr.ty` is `Nullable(T)`
//! whether the field was declared `T` or already `T | null`: the two
//! collapse into one type. The load codegen emits inside the
//! receiver-non-null branch materialises the **declared** type, so that is
//! the type tested. Peeling `expr.ty` instead stamps `!nonnull` on a load
//! that reads a null slot, and LLVM deletes the branch that tests it.
//!
//! # The journal
//!
//! Each load that materialises a pointer wrapper — a non-null one or a
//! nullable pointer wrapper — and each pointer-typed local, files the
//! assumption it earned or the premise it lacked ([`verdict`], [`journal`]);
//! the stamp is written from the same verdict. A load of anything else files
//! nothing. The weak-handle and no-class-layout cases are filed as `!nonnull`
//! without `!dereferenceable`; a nullable pointer wrapper and a raw-slot read
//! file their refusal, in the line's words.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use verdict::{BindingSite, BindingVerdict, LoadSite, LoadVerdict, SlotRead};

mod journal;
#[cfg(test)]
mod journal_tests;
mod verdict;

/// Stamp the load `!nonnull` summary on both field accesses and local
/// bindings. Field accesses carry an access-node payload
/// (`HirFieldExpr.load_attrs`); a bare `Local(id)` read does not, so its
/// load-nonnull fact lives on the binding (`HirLocal.load_nonnull`),
/// computed from the local's type and `HirLocal::nullability`: `!nonnull` on
/// an unproven binding that holds a zeroed slot's null is UB that lets the
/// optimiser delete the refcount null guards.
pub(crate) fn run(program: &mut HirProgram) {
    let mut p = LoadAbiAttrsPass {
        nullable_fields: nullable_fields(program),
        ..LoadAbiAttrsPass::default()
    };
    p.visit_program(program);
    for f in program.functions.iter_mut() {
        stamp_locals(f);
    }
}

/// Stamp `load_nonnull` on every local of `f` and file the pointer-typed ones.
fn stamp_locals(f: &mut HirFunction) {
    let function = f.id;
    let function_name = &f.name;
    for local in f.locals.iter_mut() {
        let verdict = BindingVerdict::of(&local.ty, local.nullability);
        local.set_load_nonnull(verdict.is_some_and(BindingVerdict::is_nonnull));
        if let Some(verdict) = verdict {
            verdict.file(BindingSite {
                function,
                function_name,
                local: &local.name,
            });
        }
    }
}

#[derive(Default)]
struct LoadAbiAttrsPass {
    /// The function whose body is being walked, for the journal's lines.
    function: Option<FunctionId>,
    /// Set while descending a statement whose field loads read the **slot as it
    /// is** — including the zero a fresh instance carries.
    ///
    /// The ownership guarantee `HirType::is_nonnull_pointer` states is about a
    /// *constructed* object. These statements read the field precisely because
    /// it may still hold the zero `zero_init` wrote: `synth_destructors::field_cleanup`
    /// builds that load to hand the value to `free`, which is legal on null and
    /// is the proof that the value can be null there. A refcount operation on a
    /// field is the same read — `refcount_balance`'s inc at an alias of
    /// `obj.shared`, and the synthesised destructor's dec of it.
    ///
    /// Stamping `!nonnull` on it puts two contradictory claims in one basic
    /// block. Nothing notices until a redundancy pass forwards the zero-init
    /// store into the load: LLVM then sees `null` carrying `!nonnull`, concludes
    /// the path is undefined, and deletes the function — reproduced by
    /// `optimize/safe_field_narrow_nonnull.axle` and
    /// `control_flow/match_nested_struct.axle` under `early-cse`, reachable
    /// through GVN inside `default<O2>`, and by
    /// `memory/inherited_unset_reference_field_is_torn_down.axle` for the refcount
    /// shape, which folded `main` to a bare `unreachable` at every level.
    reads_raw_slot: bool,
    /// The fields a `?.` read must not peel — see [`nullable_fields`].
    nullable_fields: HashSet<DeclaredField>,
}

impl LoadAbiAttrsPass {
    /// The type the load inside a `?.` materialises: `result` with the wrapper
    /// `?.` added peeled — unless the field's own declaration is the nullable
    /// one, and the load reads a slot that may hold null.
    fn safe_field_load_ty<'t>(&self, access: &HirFieldExpr, result: &'t HirType) -> &'t HirType {
        match result {
            HirType::Nullable(inner)
                if !self
                    .nullable_fields
                    .contains(&DeclaredField::read_by(access)) =>
            {
                inner
            }
            other => other,
        }
    }
}

/// A field named by the type that declares it and its index in that
/// declaration — the pair a field expression carries as `(origin, index)`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct DeclaredField {
    owner: TypeId,
    index: u32,
}

impl DeclaredField {
    fn read_by(access: &HirFieldExpr) -> Self {
        Self {
            owner: access.origin,
            index: access.index,
        }
    }
}

/// Every field whose declared type is itself nullable.
///
/// A `?.` read of one of these loads a slot that may hold null, so the result
/// type's `Nullable` wrapper is the field's own and not the one `?.` added.
/// Indexed as codegen's `read::class::field_type` indexes the same load.
fn nullable_fields(program: &HirProgram) -> HashSet<DeclaredField> {
    program
        .types
        .iter()
        .flat_map(|(owner, def)| {
            (0u32..)
                .zip(def.declared_fields())
                .filter(|(_, field)| matches!(field.ty, HirType::Nullable(_)))
                .map(move |(index, _)| DeclaredField {
                    owner: *owner,
                    index,
                })
        })
        .collect()
}

impl HirVisitMut for LoadAbiAttrsPass {
    /// Suspend stamping across the statements that give a field's value away to
    /// be freed. Every other statement descends normally, so the guarantee is
    /// kept everywhere it holds — this removes the metadata from the loads the
    /// compiler synthesises for reclaim, not from the ones the program wrote.
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        let raw = matches!(
            stmt.kind,
            HirStmtKind::Free(_)
                | HirStmtKind::FreeArray { .. }
                | HirStmtKind::StringFree(_)
                | HirStmtKind::ReclaimSlot { .. }
                | HirStmtKind::DropOwnedObject { .. }
                | HirStmtKind::DropTraitObject { .. }
                | HirStmtKind::DropArray { .. }
                | HirStmtKind::DropEnumPayload { .. }
        ) || refcount_statement(stmt);
        let outer = self.reads_raw_slot;
        self.reads_raw_slot = outer || raw;
        visitor::walk_hir_stmt_mut(self, stmt);
        self.reads_raw_slot = outer;
    }

    fn visit_function(&mut self, function: &mut HirFunction) {
        let outer = self.function.replace(function.id);
        visitor::walk_hir_function_mut(self, function);
        self.function = outer;
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        self.weigh_load(expr);
        walk_hir_expr_mut(self, expr);
    }
}

impl LoadAbiAttrsPass {
    /// Stamp and file the load a field access makes, when `expr` is one.
    ///
    /// The verdict is computed against the type the load materialises, before
    /// `expr.kind` is borrowed mutably. A raw-slot read is filed and left
    /// unstamped.
    fn weigh_load(&self, expr: &mut HirExpr) {
        let effective_ty = match &expr.kind {
            HirExprKind::Field(_) => &expr.ty,
            HirExprKind::SafeField(access) => self.safe_field_load_ty(access, &expr.ty),
            _ => return,
        };
        let slot = match self.reads_raw_slot {
            true => SlotRead::Raw,
            false => SlotRead::Constructed,
        };
        let verdict = LoadVerdict::of(effective_ty, slot);
        if let Some(verdict) = verdict {
            verdict.file(LoadSite {
                function: self.function,
                node: expr.id,
            });
        }
        if self.reads_raw_slot {
            return;
        }
        let nonnull = verdict.is_some_and(LoadVerdict::is_nonnull);
        let dereferenceable = verdict.and_then(LoadVerdict::dereferenceable_class);
        if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = &mut expr.kind {
            f.load_attrs.nonnull = nonnull;
            f.load_attrs.dereferenceable = dereferenceable;
        }
    }
}

/// Whether `stmt` is a bare refcount operation — the shape a compiler-inserted
/// inc / dec / weak-dec takes, an `Expression` wrapping the operator.
///
/// Split out because these are the reclaim-shaped reads the statement-kind match
/// above cannot see: they carry no statement kind of their own, and the field
/// load inside one reads a slot `zero_init` may have left at zero.
fn refcount_statement(stmt: &HirStmt) -> bool {
    let HirStmtKind::Expression(e) = &stmt.kind else {
        return false;
    };
    matches!(
        e.kind,
        HirExprKind::RefcountInc { .. } | HirExprKind::RefcountDec { .. } | HirExprKind::WeakDec(_)
    )
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, PointerNullability};

    use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
    use axle_hir::program::{HirField, HirFunction, HirProgram, HirTypeDef};

    use super::*;

    fn field_expr(ty: HirType, kind_ctor: fn(HirFieldExpr) -> HirExprKind) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            kind_ctor(HirFieldExpr {
                receiver: Box::new(HirExpr::new(
                    HirNodeId::new(1),
                    Span::dummy(),
                    HirType::User(TypeId::new(0)),
                    HirExprKind::IntLiteral(0),
                )),
                index: 0,
                origin: TypeId::new(0),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        )
    }

    fn run_on(expr: HirExpr) -> bool {
        let mut p = HirProgram::new();
        let mut f = HirFunction::default();
        f.body.result = Some(Box::new(expr));
        p.push_function(f);
        run(&mut p);
        let result = p.functions[0].body.result.as_ref().unwrap();
        match &result.kind {
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => f.load_attrs.nonnull,
            _ => panic!("unexpected expr kind"),
        }
    }

    #[test]
    fn field_of_heap_owned_pointer_is_nonnull() {
        let ty = HirType::HeapOwned(Box::new(HirType::I32));
        assert!(run_on(field_expr(ty, HirExprKind::Field)));
    }

    #[test]
    fn field_of_primitive_is_not_nonnull() {
        assert!(!run_on(field_expr(HirType::I32, HirExprKind::Field)));
    }

    #[test]
    fn field_of_nullable_is_not_nonnull() {
        let ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))));
        assert!(!run_on(field_expr(ty, HirExprKind::Field)));
    }

    /// Regression: `obj?.field` peels `Nullable<HeapOwned<T>>` before
    /// testing — the LLVM load that codegen emits inside the
    /// receiver-non-null branch loads a non-null pointer.
    #[test]
    fn safe_field_peels_nullable_then_tests() {
        let ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))));
        assert!(run_on(field_expr(ty, HirExprKind::SafeField)));
    }

    /// `h?.leaf` where `leaf` is declared `Leaf | null`: the load reads a slot
    /// that may hold null, so neither `!nonnull` nor `!dereferenceable` may be
    /// stamped on it. The `?.` result type is the same `Nullable` either way,
    /// which is why the declaration is what decides. Stamped, it lets LLVM prove
    /// `h?.leaf == null` false and fold the branch away.
    #[test]
    fn test_load_abi_attrs_safe_field_of_a_declared_nullable_field_is_not_nonnull() {
        let leaf = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(7))));
        let mut p = HirProgram::new();
        let holder = p.push_type(HirTypeDef::Class {
            name: "Holder".into(),
            base: None,
            traits: Vec::new(),
            fields: vec![HirField {
                name: "leaf".into(),
                ty: HirType::Nullable(Box::new(leaf.clone())),
                span: Span::dummy(),
                visibility: Default::default(),
            }],
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        });
        let mut access = field_expr(HirType::Nullable(Box::new(leaf)), HirExprKind::SafeField);
        if let HirExprKind::SafeField(f) = &mut access.kind {
            f.origin = holder;
        }
        let mut f = HirFunction::default();
        f.body.result = Some(Box::new(access));
        p.push_function(f);
        run(&mut p);

        let HirExprKind::SafeField(f) = &p.functions[0].body.result.as_ref().unwrap().kind else {
            panic!("the access is still a `?.` read");
        };
        assert!(
            !f.load_attrs.nonnull,
            "a declared-nullable field's load may read null"
        );
        assert_eq!(
            f.load_attrs.dereferenceable, None,
            "and nothing is promised live behind it"
        );
    }

    fn run_deref_on(expr: HirExpr) -> Option<TypeId> {
        let mut p = HirProgram::new();
        let mut f = HirFunction::default();
        f.body.result = Some(Box::new(expr));
        p.push_function(f);
        run(&mut p);
        let result = p.functions[0].body.result.as_ref().unwrap();
        match &result.kind {
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => f.load_attrs.dereferenceable,
            _ => panic!("unexpected expr kind"),
        }
    }

    /// A field that materialises `own<Class>` is stamped with the
    /// pointee class id — codegen projects its `abi_size` for
    /// `!dereferenceable(N)`.
    #[test]
    fn field_of_owned_class_stamps_pointee_class() {
        let ty = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(7))));
        assert_eq!(
            run_deref_on(field_expr(ty, HirExprKind::Field)),
            Some(TypeId::new(7))
        );
    }

    /// A `borrow<Class>` field also qualifies (immutable borrow of a
    /// live object).
    #[test]
    fn field_of_borrow_class_stamps_pointee_class() {
        let ty = HirType::Borrow(Box::new(HirType::User(TypeId::new(3))));
        assert_eq!(
            run_deref_on(field_expr(ty, HirExprKind::Field)),
            Some(TypeId::new(3))
        );
    }

    /// `weak<Class>` is NOT dereferenceable — its payload may already be
    /// freed (the strong count hit zero), so no size is promised.
    #[test]
    fn field_of_weak_class_is_not_dereferenceable() {
        let ty = HirType::HeapWeak(Box::new(HirType::User(TypeId::new(4))));
        assert_eq!(run_deref_on(field_expr(ty, HirExprKind::Field)), None);
    }

    /// A primitive-pointee field (`own<i32>`) carries no resolvable class
    /// layout — no `!dereferenceable`.
    #[test]
    fn field_of_owned_primitive_is_not_dereferenceable() {
        let ty = HirType::HeapOwned(Box::new(HirType::I32));
        assert_eq!(run_deref_on(field_expr(ty, HirExprKind::Field)), None);
    }

    /// A by-value primitive field is neither non-null nor
    /// dereferenceable.
    #[test]
    fn field_of_primitive_is_not_dereferenceable() {
        assert_eq!(
            run_deref_on(field_expr(HirType::I32, HirExprKind::Field)),
            None
        );
    }

    /// `obj?.field` peels the `Nullable` wrapper, so an `own<Class>`
    /// field under it is stamped dereferenceable on the inner-load.
    #[test]
    fn safe_field_of_owned_class_stamps_pointee_class() {
        let ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::User(
            TypeId::new(9),
        )))));
        assert_eq!(
            run_deref_on(field_expr(ty, HirExprKind::SafeField)),
            Some(TypeId::new(9))
        );
    }

    #[test]
    fn safe_field_of_non_pointer_inner_is_not_nonnull() {
        let ty = HirType::Nullable(Box::new(HirType::I32));
        assert!(!run_on(field_expr(ty, HirExprKind::SafeField)));
    }

    /// A `HeapOwned`/`Borrow`/… local's load is stamped non-null on the
    /// binding; a primitive local is not. Mirrors the field-load rule.
    #[test]
    fn local_load_nonnull_stamped_from_binding_type() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::program::HirLocal;
        let mut p = HirProgram::new();
        let mut f = HirFunction::default();
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            ty: HirType::HeapOwned(Box::new(HirType::I32)),
            nullability: PointerNullability::NonNull,
            ..Default::default()
        });
        f.locals.push(HirLocal {
            id: LocalId::new(1),
            ty: HirType::I32,
            ..Default::default()
        });
        p.push_function(f);
        run(&mut p);
        assert!(
            p.functions[0].locals[0].load_nonnull,
            "HeapOwned local load is statically non-null"
        );
        assert!(
            !p.functions[0].locals[1].load_nonnull,
            "i32 local load is not a pointer"
        );
    }

    #[test]
    fn test_local_load_nonnull_unproven_pointer_local_is_not_stamped() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::program::HirLocal;
        let mut p = HirProgram::new();
        let mut f = HirFunction::default();
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            ty: HirType::HeapShared(Box::new(HirType::I32)),
            nullability: PointerNullability::MaybeNull,
            ..Default::default()
        });
        p.push_function(f);
        run(&mut p);
        assert!(!p.functions[0].locals[0].load_nonnull);
    }
}
