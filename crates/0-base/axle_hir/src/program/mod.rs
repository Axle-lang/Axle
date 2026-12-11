//! `HirProgram` — the top-level HIR container.
//!
//! Each HIR item is addressed by a typed id so the tree stays flat and
//! cross-references stay `Copy`. AST→HIR construction is a separate phase in
//! `axle_sema`.
//!
//! This file is wiring: the struct is `hir_program`, the id-table doors
//! `doors`, the fact doors `fact_doors`. The `impl HirProgram` blocks a subject
//! owns live beside it. Sub-shapes are grouped by the question they answer —
//! `model` (what the program holds), `query` (what is asked of it), `facts`
//! (what an analysis proved) and `mint` (the node-id space) — and re-exported
//! here so callers name them through `crate::program`.

mod analyses_run;
mod doors;
mod error_mask;
mod fact_doors;
mod facts;
mod fingerprint;
mod hir_program;
#[cfg(debug_assertions)]
mod invariants;
mod mint;
mod model;
mod query;

pub use crate::tables::atomics::{AtomicCell, AtomicLowering, AtomicOperation, AtomicOrdering};
pub use crate::tables::intrinsics::IntrinsicLowering;
pub use analyses_run::AnalysesRun;
pub use axle_common::DataInit;
pub use doors::ClauseInstalled;
pub use error_mask::{ErrorMask, ErrorRanks};
pub use facts::class_facts::ClassFacts;
pub use facts::class_invariant::{HirClassInvariant, HirFieldTerm};
pub use facts::loop_guard::{GuardOperands, HirLoopGuardRanges};
pub use facts::ownership_proofs::{FieldPayloadOwnership, OwnershipProofs};
pub use facts::return_bound::HirReturnBound;
pub use fingerprint::hash_program;
pub use hir_program::HirProgram;
pub use mint::node_id_alloc::NodeIdAllocator;
pub use mint::node_id_uniqueness::duplicate_node_ids;
pub use model::alloc_strategy::{ArrayCountCheck, ArrayCountProof, CountCeiling, HirAllocStrategy};
pub use model::analysis_doors::ArrayFormWrite;
pub use model::annotation_value::AnnotationValue;
pub use model::async_drop::{ArrayRelease, AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop};
pub use model::binding::{
    ContainerMove, HirLocal, HirParameter, LaunchJoins, LocalRole, ParamAbiAttrs,
    ParamRcConvention, SlotClass,
};
pub use model::body_keep::BodyKeep;
pub use model::caller_elements::CallerElements;
pub use model::dispatch_tables::{
    ImplMethod, TraitBoxRow, TraitDefaultImpl, TraitEdgeArgs, WhenMethod,
};
pub use model::function::HirFunction;
pub use model::function_hints::{
    CallConvention, FailureRecord, FpMode, FunctionAddress, Heat, InlineHint, InlineRequest, Wait,
};
pub use model::function_kind::HirFunctionKind;
pub use model::lambda::HirLambda;
pub use model::object_address::ObjectAddress;
pub use model::owned_children::OwnedChild;
pub use model::param_passing::ParamPassing;
pub use model::reach::Reach;
pub use model::type_def::{
    DeclaredKind, HirConstValue, HirEnumVariant, HirField, HirGlobal, HirTraitMethod, HirTypeDef,
};
pub use model::upsert::{MapUpsertOps, UpsertRole};
pub use query::accessor::HirAccessor;
pub use query::call_resolve::CalleeReceiver;
pub use query::hierarchy::{base_chain_of, base_chain_walk, class_base_of};
pub use query::native_result::DeclaredNativeResult;
pub use query::trait_call_arms::{TraitCallArm, TraitCallSlot, TraitRowTooShort};
pub use query::trait_conformance::TraitBinding;
pub use query::trait_queries::{class_implements, collect_trait_closure, trait_chain_reaches};

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::ids::{FunctionId, GlobalId, TypeId};
    use crate::stmt::HirBlock;
    use crate::ty::HirType;

    #[test]
    fn empty_program_construction() {
        let p = HirProgram::new();
        assert!(p.functions.is_empty());
        assert!(p.types.is_empty());
        assert!(p.lambdas.is_empty());
    }

    #[test]
    fn push_function_assigns_id() {
        let mut p = HirProgram::new();
        let f = HirFunction {
            id: FunctionId::new(999), // will be overwritten
            name: "main".into(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        };
        let id = p.push_function(f);
        assert_eq!(id, FunctionId::new(0));
        assert_eq!(p.function(id).name, "main");
    }

    #[test]
    fn intern_string_dedupes() {
        let mut p = HirProgram::new();
        let a = p.intern_string("hello".into());
        let b = p.intern_string("hello".into());
        let c = p.intern_string("world".into());
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(p.string(a), "hello");
        assert_eq!(p.string(c), "world");
    }

    /// The three tables mint ids from their own length, independently of
    /// one another and of anything pushed before — an append after other
    /// appends lands one past the last id, never on a slot already handed
    /// out. This is the whole write-once contract the vectors carry: they
    /// are append-only, not frozen.
    #[test]
    fn test_push_ids_are_the_table_length_at_push() {
        let mut p = HirProgram::new();
        let f = |name: &str| HirFunction {
            name: name.into(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        };
        let alias = |name: &str| HirTypeDef::Alias {
            name: name.into(),
            target: HirType::I32,
            span: Span::dummy(),
        };
        let g = |name: &str| HirGlobal {
            id: GlobalId::new(999),
            name: name.into(),
            ty: HirType::I32,
            init: HirConstValue::Int(0),
            span: Span::dummy(),
        };
        assert_eq!(p.push_function(f("a")), FunctionId::new(0));
        assert_eq!(p.push_type(alias("A")), TypeId::new(0));
        assert_eq!(p.push_global(g("G")), GlobalId::new(0));
        assert_eq!(p.push_function(f("b")), FunctionId::new(1));
        assert_eq!(p.push_function(f("c")), FunctionId::new(2));
        assert_eq!(p.push_type(alias("B")), TypeId::new(1));
        let gid = p.push_global(g("H"));
        assert_eq!(gid, GlobalId::new(1));
        assert_eq!(p.globals[gid.0 as usize].id, gid);
        assert_eq!(p.function(FunctionId::new(2)).name, "c");
    }

    #[test]
    fn push_type_assigns_id() {
        let mut p = HirProgram::new();
        let id = p.push_type(HirTypeDef::Alias {
            name: "Int".into(),
            target: HirType::I32,
            span: Span::dummy(),
        });
        assert_eq!(id, TypeId::new(0));
        assert!(matches!(p.type_def(id), HirTypeDef::Alias { .. }));
    }
}
