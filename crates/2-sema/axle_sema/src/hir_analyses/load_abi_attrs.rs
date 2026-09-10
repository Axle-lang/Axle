//! Stamp the load `!nonnull` + `!dereferenceable` summary for every
//! field access (`HirFieldExpr.load_attrs`) and the load `!nonnull`
//! fact for every local binding (`HirLocal.load_nonnull`) in the
//! program.
//!
//! The rule mirrors the parameter-side `analysis::param_abi_attrs`:
//! a field load whose materialised value is one of the owning /
//! borrowing pointer wrappers (`HeapOwned<T>` / `HeapShared<T>` /
//! `HeapWeak<T>` / `Borrow<T>` / `ArenaRef<T>`) is guaranteed non-null
//! by Axle's ownership system. Codegen reads `field.load_attrs.nonnull`
//! and attaches the `!nonnull` metadata to the LLVM load instruction
//! ; the predicate itself lives on [`HirType::is_nonnull_pointer`],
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
//! # `SafeField` peeling
//!
//! For `obj?.field` (`HirExprKind::SafeField`), `expr.ty` is
//! `Nullable(inner)` because the access produces a Nullable result
//! (`null` if the receiver was null). The LLVM load that codegen
//! emits inside the load branch lives **before** the wrap into
//! Nullable — at that point the value IS non-null (the receiver
//! was non-null AND the field is HeapOwned/HeapShared/Borrow).
//! The stamp must peel the Nullable wrapper before testing so the
//! `!nonnull` metadata attaches as it did pre-stamp.

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{visitor, HirStmtKind};
use axle_hir::{HirExpr, HirExprKind, HirProgram, HirType, TypeId};

/// The pointee class id when `ty` is an `own` / `shared` / `borrow` /
/// `arenaref` of a user class — the deref-eligible set. `weak` is
/// deliberately excluded (its payload may already be freed, so its bytes
/// are not guaranteed dereferenceable); `Nullable<T>` and non-class
/// shapes yield `None`. Mirrors the parameter-side
/// `attrs/param_attrs/dereferenceable.rs` gate.
fn deref_class(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::Borrow(_)
        | HirType::ArenaRef(_, _) => ty.peel_class_id(),
        _ => None,
    }
}

/// Stamp the load `!nonnull` summary on both field accesses and local
/// bindings. Field accesses carry an access-node payload
/// (`HirFieldExpr.load_attrs`); a bare `Local(id)` read does not, so its
/// load-nonnull fact lives on the binding (`HirLocal.load_nonnull`),
/// computed from the local's own type.
pub(crate) fn run(program: &mut HirProgram) {
    let mut p = LoadAbiAttrsPass::default();
    p.visit_program(program);
    for f in program.functions.iter_mut() {
        for local in f.locals.iter_mut() {
            local.load_nonnull = local.ty.is_nonnull_pointer();
        }
    }
}

#[derive(Default)]
struct LoadAbiAttrsPass {
    /// Set while descending a statement whose field loads read the **slot as it
    /// is** — including the zero a fresh instance carries.
    ///
    /// The ownership guarantee `HirType::is_nonnull_pointer` states is about a
    /// *constructed* object. These statements read the field precisely because
    /// it may still hold the zero `zero_init` wrote: `synth_dtor::field_cleanup`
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
    /// `memory/unset_shared_field_is_torn_down_once.axle` for the refcount
    /// shape, which folded `main` to a bare `unreachable` at every level.
    reads_raw_slot: bool,
}

impl HirVisitMut for LoadAbiAttrsPass {
    /// Suspend stamping across the statements that give a field's value away to
    /// be freed. Every other statement descends normally, so the guarantee is
    /// kept everywhere it holds — this removes the metadata from the loads the
    /// compiler synthesises for reclaim, not from the ones the program wrote.
    fn visit_stmt(&mut self, stmt: &mut axle_hir::HirStmt) {
        let raw = matches!(
            stmt.kind,
            HirStmtKind::Free(_)
                | HirStmtKind::FreeArray { .. }
                | HirStmtKind::StringFree(_)
                | HirStmtKind::ReclaimSlot { .. }
                | HirStmtKind::DropOwnedObject { .. }
                | HirStmtKind::DropArray { .. }
                | HirStmtKind::DropEnumPayload { .. }
        ) || refcount_statement(stmt);
        let outer = self.reads_raw_slot;
        self.reads_raw_slot = outer || raw;
        visitor::walk_hir_stmt_mut(self, stmt);
        self.reads_raw_slot = outer;
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if self.reads_raw_slot {
            walk_hir_expr_mut(self, expr);
            return;
        }
        // Compute both facts against the load's *effective* type before
        // borrowing `expr.kind` mutably. For `Field` the effective type
        // is `expr.ty`; for `SafeField` (`obj?.field`) the LLVM load
        // codegen emits inside the receiver-non-null branch materialises
        // the inner (non-null) type, so peel the `Nullable` wrapper.
        let effective_ty = match &expr.kind {
            HirExprKind::Field(_) => Some(&expr.ty),
            HirExprKind::SafeField(_) => Some(match &expr.ty {
                HirType::Nullable(inner) => inner.as_ref(),
                other => other,
            }),
            _ => None,
        };
        if let Some(ty) = effective_ty {
            let nonnull = ty.is_nonnull_pointer();
            let dereferenceable = deref_class(ty);
            if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = &mut expr.kind {
                f.load_attrs.nonnull = nonnull;
                f.load_attrs.dereferenceable = dereferenceable;
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// Whether `stmt` is a bare refcount operation — the shape a compiler-inserted
/// inc / dec / weak-dec takes, an `Expression` wrapping the operator.
///
/// Split out because these are the reclaim-shaped reads the statement-kind match
/// above cannot see: they carry no statement kind of their own, and the field
/// load inside one reads a slot `zero_init` may have left at zero.
fn refcount_statement(stmt: &axle_hir::HirStmt) -> bool {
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
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirExpr, HirExprKind, HirFieldExpr, HirFunction, HirNodeId, HirProgram, HirType, TypeId,
    };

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
        use axle_hir::{HirLocal, LocalId};
        let mut p = HirProgram::new();
        let mut f = HirFunction::default();
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            ty: HirType::HeapOwned(Box::new(HirType::I32)),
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
}
