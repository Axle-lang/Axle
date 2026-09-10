//! Emit the actual cleanup statement for one owning binding.
//!
//! `mk_dec_stmt` picks the right shape — `StackDtor` for stack-promoted
//! classes with a `drop()`, `FreeArray` for dynamic `T[]` buffers
//! (with a per-element cleanup discriminator), `RefcountDec` for
//! `Shared<T>` bindings.

use axle_diagnostics::Span;
use axle_hir::{ArrayElementCleanup, EnvTier, NodeBuilder, PointerNullability};
use axle_hir::{ArraySize, HirExprKind, HirStmt, HirStmtKind, HirType, LocalId};

use super::Walker;
use crate::error::SemanticError;

impl Walker<'_> {
    pub(super) fn mk_dec_stmt(&mut self, local: LocalId, span: Span) -> HirStmt {
        // The binding's recorded type drives the emitted cleanup
        // shape. Reaching this code with a `LocalId` the function
        // never declared means the scope tracker drifted from the
        // function's local table — surface a typed diagnostic and
        // emit an `Error` statement so the rest of the block still
        // walks.
        let Some(local_ty) = self.local_tys.get(&local).cloned() else {
            self.errors.push(SemanticError::cleanup_local_type_missing(
                local.0,
                self.fn_span,
            ));
            return HirStmt::new(HirStmtKind::Error, span);
        };
        // An owning-payload enum local: free the active variant's owned
        // fields by tag at scope exit. The enum is an inline value — no
        // allocation to free, just the embedded resources.
        if let HirType::User(enum_id) = &local_ty {
            if self.owning_enums.contains(enum_id) {
                return HirStmt::new(
                    HirStmtKind::DropEnumPayload {
                        local,
                        enum_ty: *enum_id,
                    },
                    span,
                );
            }
        }
        // A `let g = make(...)` closure-env owner: free the heap environment
        // once at scope exit. Only heap-env closures are registered here (a
        // stack env is reclaimed with the frame), so the tier is always
        // `Heap`. The stamped layout names each co-owned `Shared<T>` field
        // whose strong count the teardown drops before freeing the buffer.
        if let Some(layout) = self.closure_env_layout(local) {
            let (field_tys, owned_fields) = (layout.field_tys, layout.owned_fields);
            return HirStmt::new(
                HirStmtKind::DropClosureEnv {
                    env_local: local,
                    tier: EnvTier::Heap,
                    field_tys,
                    owned_fields,
                },
                span,
            );
        }
        let inner = self.build_expr(span, local_ty.clone(), HirExprKind::Local(local));
        // A stdlib handle-class owner: `close(handle)` exactly once at scope
        // exit. The teardown `FunctionId` was resolved at registration off
        // `HirProgram::stdlib_handle_teardowns` (keyed by the class TypeId) and
        // is copied onto the statement so codegen needs no second lookup —
        // it lowers `CloseStdlibHandle` to a single `close` FFI call.
        if let HirType::User(handle_id) = &local_ty {
            if let Some(&teardown) = self.handle_teardowns.get(handle_id) {
                return HirStmt::new(
                    HirStmtKind::CloseStdlibHandle {
                        handle: inner,
                        teardown,
                    },
                    span,
                );
            }
        }
        // A heap array buffer local (`T[N](v)` / `malloc<T>(n)`) freed
        // tier-correctly — the plan (header + libc/huge size) was
        // resolved at registration from the init's alloc strategy.
        if let Some(plan) = self.buffer_plan(local) {
            // An owning-element array (`Shared<U>[]`, owned-class-with-dtor
            // `[]`) must dec / dtor each live slot before the buffer is freed.
            // Such a local is typed `HeapOwned<elem>`; peel one level to the
            // element and classify it. When the element needs a
            // per-slot cleanup AND the buffer is the header-prefixed libc
            // shape `FreeArray` codegen frees (it reads the length header and
            // frees the base at `ptr - 16`), emit `FreeArray` — which carries
            // the per-slot walk — instead of the cleanup-less `DropArray`. A
            // POD element keeps `DropArray` (no per-slot work, no cost); the
            // rare owning header-less `ArrayRepeat` / huge-tier buffers also
            // keep `DropArray` and leak their elements (memory-safe) pending
            // the unified tier+header+per-element teardown. The buffer is
            // zero-initialised for owning elements (sema's `zero_data`), so
            // the per-slot `RefcountDec` is null-safe over unwritten capacity.
            let elem_cleanup = local_ty
                .peel_pointer()
                .map(|e| self.classify_array_element(e, local))
                .unwrap_or(ArrayElementCleanup::None);
            if plan.has_header
                && plan.huge_size.is_none()
                && !matches!(elem_cleanup, ArrayElementCleanup::None)
            {
                return HirStmt::new(
                    HirStmtKind::FreeArray {
                        ptr: inner,
                        element_cleanup: elem_cleanup,
                    },
                    span,
                );
            }
            // `DropArray` frees `ptr - ARRAY_HEADER_SIZE` with no null guard,
            // where the `FreeArray` beside it carries one. That asymmetry is
            // sound because the two serve different populations, not the same
            // one: a binding reaches here only with a registered buffer plan —
            // its initialiser *was* the tracked allocation — and sema refuses
            // to assign `null` to a `T[]` slot, so it cannot become null before
            // the scope ends. The guarded `FreeArray` below covers the other
            // population, a dynamic `T[]` with no plan (a field read, a call
            // result), whose provenance says nothing about nullness.
            return HirStmt::new(
                HirStmtKind::DropArray {
                    ptr: inner,
                    has_header: plan.has_header,
                    free_size: plan.huge_size,
                },
                span,
            );
        }
        if let Some(class) = self.stack_dtor_class(local) {
            // A binding carries `ReleasePlan::StackDtor` only when
            // its init is `HirExprKind::StackAlloc(...)` of a user
            // class with a registered destructor — never a heap
            // array. The invariant is documented in
            // `stack_alloc_class_with_dtor` ; this assert pins it
            // so a future change to that helper can't silently
            // route a dynamic array through `StackDtor` (which
            // would call the dtor on the array head pointer and
            // skip the per-slot walk).
            debug_assert!(
                !local_ty.is_dynamic_array(),
                "stack_dtor binding {local:?} is a dynamic array — \
                 stack_alloc_class_with_dtor should never register \
                 array bindings"
            );
            // The receiver crosses as a **pointer** — every destructor's `self`
            // does. A stack-promoted class local already holds one, so its
            // read is the operand. A **struct** local *is* the storage, so the
            // operand is its address: reading it would hand the teardown the
            // struct by value, and codegen refuses that rather than freeing a
            // field off a copy.
            let ptr = if matches!(&local_ty, HirType::User(id) if self.struct_values.contains(id)) {
                let addr = HirType::HeapOwned(Box::new(local_ty.clone()));
                self.build_expr(span, addr, HirExprKind::AddrOf(Box::new(inner)))
            } else {
                inner
            };
            return HirStmt::new(HirStmtKind::StackDtor { class, ptr }, span);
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
            let element_cleanup = self.classify_array_element(elem, local);
            return HirStmt::new(
                HirStmtKind::FreeArray {
                    ptr: inner,
                    element_cleanup,
                },
                span,
            );
        }
        // A plain `HeapOwned<T>` object (or `Nullable<HeapOwned<T>>`):
        // dtor-then-`libc::free` at the raw pointer (no header offset).
        // Reached only for bindings `handle_stmt` registered with a real
        // heap init, so the `free` is the sole release.
        if let Some(nullable) = super::drop_owned_object_nullable(&local_ty) {
            // The class of the object, whether or not it has a destructor:
            // codegen needs it to pick the release matching the allocation,
            // and asks the destructor question separately.
            let class_id = local_ty.peel_class_id();
            return HirStmt::new(
                HirStmtKind::DropOwnedObject {
                    class_id,
                    ptr: inner,
                    nullable,
                },
                span,
            );
        }
        // A `Weak<T>` local releases its weak ref (`axle_weak_decrement`)
        // — NOT a strong refcount dec. Distinct from the `HeapShared` /
        // `Nullable<HeapShared>` fallthrough below.
        if matches!(&local_ty, HirType::HeapWeak(_)) {
            let dec = self.build_expr(span, HirType::Unit, HirExprKind::WeakDec(Box::new(inner)));
            return HirStmt::new(HirStmtKind::Expression(dec), span);
        }
        let class_id = inner.ty.peel_class_id();
        let dec = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountDec {
                nullability: PointerNullability::of_operand(&inner),
                class_id,
                inner: Box::new(inner),
                atomicity: Default::default(),
            },
        );
        HirStmt::new(HirStmtKind::Expression(dec), span)
    }
}

#[cfg(test)]
mod tests {
    use crate::hir_passes::drop_insertion;
    use crate::hir_passes::drop_insertion::returns_fresh::ReturnedStorage;
    use crate::hir_passes::drop_insertion::ClosureEnvDrop;
    use axle_sema_kernel::ownership::ReleaseLedger;

    use super::super::ScopeSerial;
    use super::*;
    use crate::hir_passes::LocalMinter;
    use axle_common::Mutability;
    use axle_hir::{
        HirAllocStrategy, HirAllocation, HirBlock, HirExpr, HirFunction, HirLocal, HirNodeId,
        HirProgram, HirVariableDecl, NodeIdAllocator, TypeId,
    };
    use axle_hir_facts::ownership::retention::OwnershipFacts;
    use std::collections::{HashMap, HashSet};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::I32))
    }

    /// The program-level tables a bare [`Walker`] borrows. Owned here so
    /// each test builds a walker over exactly the `local_tys` it needs and
    /// can read the diagnostics back after the walker borrow ends.
    struct Fixture {
        ids: NodeIdAllocator,
        errors: Vec<SemanticError>,
        destructors: HashSet<TypeId>,
        owning_enums: HashSet<TypeId>,
        struct_values: HashSet<TypeId>,
        facts: OwnershipFacts,
        returns_owned_fresh: Vec<ReturnedStorage>,
        returns_owned_closure: Vec<Option<ClosureEnvDrop>>,
        unwind_stamps: HashMap<HirNodeId, Vec<HirStmt>>,
        handle_teardowns: HashMap<TypeId, axle_hir::FunctionId>,
        native_fns: HashSet<u32>,
        opaque_returns: HashSet<u32>,
    }

    impl Fixture {
        fn new() -> Self {
            Fixture {
                ids: NodeIdAllocator::new(0),
                errors: Vec::new(),
                destructors: HashSet::new(),
                owning_enums: HashSet::new(),
                struct_values: HashSet::new(),
                facts: OwnershipFacts::from_tables(Vec::new(), Vec::new()),
                returns_owned_fresh: Vec::new(),
                returns_owned_closure: Vec::new(),
                unwind_stamps: HashMap::new(),
                handle_teardowns: HashMap::new(),
                native_fns: HashSet::new(),
                opaque_returns: HashSet::new(),
            }
        }

        fn walker(&mut self, local_tys: Vec<(LocalId, HirType)>) -> Walker<'_> {
            Walker {
                ids: &mut self.ids,
                self_param: None,
                next_scope_serial: ScopeSerial(0),
                adopted_params: HashSet::new(),
                scopes: Vec::new(),
                local_tys: local_tys.into_iter().collect(),
                errors: &mut self.errors,
                fn_span: sp(),
                loop_scope_depth: Vec::new(),
                decl_scope: HashMap::new(),
                handed_on: HashSet::new(),
                field_aliases: HashMap::new(),
                handle_teardowns: &self.handle_teardowns,
                destructors: &self.destructors,
                rebound_locals: HashSet::new(),
                dtor_elided_containers: HashSet::new(),
                minter: LocalMinter::from_seed(0),
                releases: ReleaseLedger::new(),
                owning_enums: &self.owning_enums,
                struct_values: &self.struct_values,
                sole_use_temps: Default::default(),
                facts: &self.facts,
                returns_owned_fresh: &self.returns_owned_fresh,
                returns_owned_closure: &self.returns_owned_closure,
                native_fns: &self.native_fns,
                opaque_returns: &self.opaque_returns,
                unwind_stamps: &mut self.unwind_stamps,
                reclaim_locals: HashSet::new(),
                reclaim_flow_sites: HashSet::new(),
                sole_object_owners: HashSet::new(),
            }
        }
    }

    /// A `Shared<T>` binding at scope exit releases one strong reference:
    /// the emitted statement is an `Expression(RefcountDec)` whose operand
    /// reads the binding itself — the shape codegen's decrement-and-drop
    /// block consumes.
    #[test]
    fn test_mk_dec_stmt_shared_binding_emits_refcount_dec_on_local() {
        let mut fx = Fixture::new();
        let mut w = fx.walker(vec![(LocalId::new(0), shared_ty())]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        match &stmt.kind {
            HirStmtKind::Expression(e) => match &e.kind {
                HirExprKind::RefcountDec { inner, .. } => {
                    assert!(
                        matches!(inner.kind, HirExprKind::Local(id) if id == LocalId::new(0)),
                        "the dec must read the Shared binding itself"
                    );
                }
                _ => panic!("a Shared binding must dec via RefcountDec"),
            },
            _ => panic!("a Shared binding's cleanup must be an Expression statement"),
        }
        assert!(
            fx.errors.is_empty(),
            "a declared binding must emit its dec without a diagnostic"
        );
    }

    /// A `HeapOwned<T>` binding (a `try_unwrap` recovery / fresh-call
    /// owner) is torn down with `DropOwnedObject`: dtor-then-free at the
    /// raw pointer, non-nullable for the strict `HeapOwned` form, with no
    /// destructor class when the payload has none registered.
    #[test]
    fn test_mk_dec_stmt_owned_object_emits_drop_owned_object() {
        let mut fx = Fixture::new();
        let owned = HirType::HeapOwned(Box::new(HirType::I32));
        let mut w = fx.walker(vec![(LocalId::new(0), owned)]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        match &stmt.kind {
            HirStmtKind::DropOwnedObject {
                class_id,
                ptr,
                nullable,
            } => {
                assert!(class_id.is_none(), "no destructor registered for i32");
                assert!(!*nullable, "a strict HeapOwned binding is non-nullable");
                assert!(
                    matches!(ptr.kind, HirExprKind::Local(id) if id == LocalId::new(0)),
                    "the drop must free the binding's own pointer"
                );
            }
            _ => panic!("a HeapOwned binding must be released via DropOwnedObject"),
        }
    }

    /// A dynamic `T[]` binding with no registered buffer plan rides the
    /// `FreeArray` path; a POD element type carries no per-slot cleanup.
    #[test]
    fn test_mk_dec_stmt_dynamic_array_emits_free_array_pod_cleanup() {
        let mut fx = Fixture::new();
        let arr = HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I32),
        };
        let mut w = fx.walker(vec![(LocalId::new(0), arr)]);
        let stmt = w.mk_dec_stmt(LocalId::new(0), sp());
        match &stmt.kind {
            HirStmtKind::FreeArray {
                ptr,
                element_cleanup,
            } => {
                assert!(
                    matches!(element_cleanup, ArrayElementCleanup::None),
                    "a POD element type needs no per-slot cleanup"
                );
                assert!(matches!(ptr.kind, HirExprKind::Local(_)));
            }
            _ => panic!("a dynamic T[] binding must be released via FreeArray"),
        }
    }

    /// A `LocalId` the function never declared means the scope tracker
    /// drifted from the local table: `mk_dec_stmt` must surface a typed
    /// diagnostic and emit an `Error` statement — never a dec over an
    /// unknown type (CONV-023: an impossible case is data, not a crash).
    #[test]
    fn test_mk_dec_stmt_unknown_local_emits_error_stmt_not_dec() {
        let mut fx = Fixture::new();
        let mut w = fx.walker(Vec::new());
        let stmt = w.mk_dec_stmt(LocalId::new(7), sp());
        assert!(
            matches!(stmt.kind, HirStmtKind::Error),
            "an undeclared binding must produce an Error statement, not a cleanup"
        );
        assert_eq!(
            fx.errors.len(),
            1,
            "the missing-type drift must record exactly one diagnostic"
        );
    }

    /// A `Shared` binding consumed by a `Shared::try_unwrap` transition has
    /// its storage reclaimed by the transition lowering itself — the full
    /// pass must emit NO scope-exit `RefcountDec` for it, or the count is
    /// dropped twice (double-free).
    #[test]
    fn test_run_transition_consumed_binding_emits_no_dec() {
        let s = LocalId::new(0);
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::SharedAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: s,
                name: "s".into(),
                ty: shared_ty(),
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let unwrap = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32)))),
            HirExprKind::TryUnwrapShared(Box::new(axle_hir::HirTryUnwrap {
                inner: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    shared_ty(),
                    HirExprKind::Local(s),
                )),
                nullability: Default::default(),
            })),
        );
        let consume = HirStmt::new(HirStmtKind::Expression(unwrap), sp());
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(vec![decl, consume], sp()),
            locals: vec![HirLocal {
                id: s,
                name: "s".into(),
                ty: shared_ty(),
                span: sp(),
                ..Default::default()
            }],
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        // `escape_promote` is mandatory, so a real program carries the bit; a
        // hand-built one must say so or the pass refuses it.
        prog.analyses_run.escape_analysis = true;
        drop_insertion::run(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        let dec_count = prog.functions[0]
            .body
            .stmts
            .iter()
            .filter(|st| match &st.kind {
                HirStmtKind::Expression(e) => {
                    matches!(e.kind, HirExprKind::RefcountDec { .. })
                }
                _ => false,
            })
            .count();
        assert_eq!(
            dec_count, 0,
            "a transition-consumed Shared binding must not also get a scope-exit dec"
        );
    }
}
