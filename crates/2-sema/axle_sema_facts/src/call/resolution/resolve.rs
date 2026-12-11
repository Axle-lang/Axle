//! The one resolution of a call site to the body it enters.
//!
//! Entry: a [`HirProgram`] plus a [`CtorIndex`] built from it. Exit: a total
//! [`CallEdge`] per target, and per allocation node that runs a constructor.
//!
//! Every interprocedural pass calls into here from inside its own body walk,
//! so the resolution costs no extra traversal and exists in one copy. The
//! three facts it settles are the three that were being re-derived: the
//! positional `Function` / `Method` lookup, the class → constructor name
//! index, and the fact that a `new T(...)` carries a constructor edge the
//! expression walk sees as an allocation rather than a call.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::{FnAbi, HirType};
use axle_hir_core::verdict::ArrayElementCleanup;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::query::indices::TypeIndices;
use axle_hir::stmt::HirStmtKind;

use crate::call::edge::CallEdge;

/// `FunctionId` → its position in `program.functions`, built once.
///
/// `push_function` mints ids densely, so the id **is** the index. Every
/// table built by enumerating that vector is addressed by position and every
/// resolution answers with an id, so the two meet at each seam between them —
/// and agree only by a property nothing enforces. A mismatch costs no panic:
/// both numbers are in range, so a lookup lands on another function's row and
/// answers confidently about the wrong body.
#[derive(Debug)]
pub struct FunctionIndex {
    at: HashMap<FunctionId, usize>,
}

impl FunctionIndex {
    /// Index every function of the program.
    pub fn new(program: &HirProgram) -> Self {
        Self {
            at: program
                .functions
                .iter()
                .enumerate()
                .map(|(i, f)| (f.id, i))
                .collect(),
        }
    }

    /// The position of `fid`, or `None` for an id this program does not hold.
    ///
    /// Propagated, never defaulted: a caller that cannot situate a callee has
    /// learned something, and each loses a different thing by dropping it.
    pub fn of(&self, fid: FunctionId) -> Option<usize> {
        self.at.get(&fid).copied()
    }
}

/// Class `TypeId` → its constructor's `FunctionId`, built once.
///
/// Wraps [`HirProgram::ctor_fid_by_class`] so a consumer holds the index as a
/// named value with the miss classification attached, rather than a bare map
/// each pass re-interprets. Build it once per pass run and hand it to every
/// [`resolve_target`] / [`resolve_alloc`] call: the map costs O(F + T) and
/// building it per call site would be O(F · sites).
#[derive(Debug)]
pub struct CtorIndex {
    by_class: HashMap<TypeId, FunctionId>,
    /// The handle classes whose synthesised `_new` declares `throws`.
    ///
    /// Read off the ctor the synthesising pass nominated in
    /// [`axle_hir::program::ClassFacts::handle_ctor`], the only entry that says which
    /// of a handle class's methods is its constructor. The miss on
    /// `by_class` is structural for these classes (the ctor is registered
    /// under its mangled symbol, not `ctor_of`), so the error set has to be
    /// carried on the miss itself or every consumer would re-read it.
    handle_ctor_throws: HashSet<TypeId>,
}

impl CtorIndex {
    /// Index every class' constructor.
    pub fn build(program: &HirProgram) -> Self {
        Self::build_with(program, &FunctionIndex::new(program))
    }

    /// [`Self::build`] for a caller that already holds the program's
    /// [`FunctionIndex`], so the graph build does not index the function
    /// table twice.
    pub fn build_with(program: &HirProgram, functions: &FunctionIndex) -> Self {
        // Every miss goes **into** the set, and there are two of them: a class
        // that nominates no ctor at all (`abandon_dispatch` clears the
        // nomination on a metadata drift, and leaves the class on the handle
        // circuit), and one whose nomination cannot be situated in the
        // function table. Both say the same thing — the error set could not be
        // read — and reading "no error set" out of either is the one direction
        // that swallows an exception at every `new C(...)`. The scan is keyed
        // on handle-class membership rather than on the nomination, so the
        // absent nomination is a miss here instead of falling out of the walk.
        let handle_ctor_throws = program
            .stdlib_handle_classes
            .iter()
            .copied()
            .filter(|class| {
                let nominated = program
                    .types
                    .get(class.0 as usize)
                    .and_then(|(_, def)| def.class_facts())
                    .and_then(|facts| facts.handle_ctor);
                let Some(fid) = nominated else {
                    return true;
                };
                functions
                    .of(fid)
                    .and_then(|at| program.functions.get(at))
                    .is_none_or(|f| !f.throws.is_empty())
            })
            .collect();
        Self {
            by_class: program.ctor_fid_by_class(),
            handle_ctor_throws,
        }
    }

    /// The constructor of `class`, when one is registered by name.
    pub fn get(&self, class: TypeId) -> Option<FunctionId> {
        self.by_class.get(&class).copied()
    }

    /// The constructor edge of `class` — resolved, or a miss carrying whether
    /// the class is a stdlib handle and whether that handle's `_new` declares
    /// `throws` (see [`CallEdge::UnresolvedCtor`]).
    pub(crate) fn edge(&self, program: &HirProgram, class: TypeId) -> CallEdge {
        match self.get(class) {
            Some(fid) => CallEdge::Ctor(fid),
            None => {
                let stdlib_handle = program.stdlib_handle_classes.contains(&class);
                CallEdge::UnresolvedCtor {
                    class,
                    stdlib_handle,
                    // Derived here, not read from a distant invariant: only a
                    // handle class nominates a `handle_ctor` to read the set
                    // from, and this line is what makes the field's doc true.
                    handle_ctor_throws: stdlib_handle && self.handle_ctor_throws.contains(&class),
                }
            }
        }
    }
}

/// Class `TypeId` → its destructor's `FunctionId`, built once.
///
/// The destructor a compiler-inserted teardown runs is named by the class, not
/// by a call site, so a reader of call sites alone never sees the body.
#[derive(Debug)]
pub struct DtorIndex {
    by_class: HashMap<TypeId, FunctionId>,
}

impl DtorIndex {
    /// Index every class' destructor, through the one registry the program
    /// resolves them by.
    pub fn build(program: &HirProgram) -> Self {
        Self {
            by_class: TypeIndices::compute(program).destructors,
        }
    }

    /// The destructor of `class`, when one is registered.
    pub fn get(&self, class: TypeId) -> Option<FunctionId> {
        self.by_class.get(&class).copied()
    }
}

/// The body a compiler-inserted teardown statement runs on the frame that
/// executes it: the class destructor of a stack or owned object, or the
/// handle class's native release. `None` for a statement that runs no
/// user-visible body, and for a run-time dispatch — one statement that can run
/// any implementer's destructor has no single body, and is read through
/// [`resolve_dispatch_cleanup_stmts`] instead.
pub fn resolve_cleanup_stmt(dtors: &DtorIndex, kind: &HirStmtKind) -> Option<FunctionId> {
    if let HirStmtKind::StackDtor { class, .. }
    | HirStmtKind::DropOwnedObject {
        class_id: Some(class),
        ..
    } = kind
    {
        return dtors.get(*class);
    }
    if let HirStmtKind::CloseStdlibHandle { teardown, .. } = kind {
        return Some(*teardown);
    }
    None
}

/// The destructor bodies a teardown statement can run when its target is a
/// run-time dispatch: a `Trait` value, or a per-slot array cleanup whose
/// element type is a trait. The set is the trait's implementer closure — the
/// same tag set codegen's `switch` covers — filtered to the implementers that
/// register a destructor.
///
/// Empty for every single-body teardown, which is [`resolve_cleanup_stmt`]'s
/// domain.
pub fn resolve_dispatch_cleanup_stmts(
    program: &HirProgram,
    dtors: &DtorIndex,
    kind: &HirStmtKind,
) -> Vec<FunctionId> {
    let trait_id = match kind {
        HirStmtKind::DropTraitObject { trait_id, .. } => *trait_id,
        HirStmtKind::FreeArray {
            element_cleanup: ArrayElementCleanup::TraitObject(trait_id),
            ..
        }
        | HirStmtKind::ReclaimSlot {
            cleanup: ArrayElementCleanup::TraitObject(trait_id),
            ..
        } => *trait_id,
        _ => return Vec::new(),
    };
    program
        .trait_impl_closure(trait_id)
        .into_iter()
        .filter_map(|class| dtors.get(class))
        .collect()
}

/// The destructor a compiler-inserted `Shared<T>` release runs when it drops
/// the last reference — over-approximated to every release, since whether it
/// is the last is decided at run time.
pub fn resolve_cleanup_expr(dtors: &DtorIndex, kind: &HirExprKind) -> Option<FunctionId> {
    if let HirExprKind::RefcountDec {
        class_id: Some(class),
        ..
    } = kind
    {
        return dtors.get(*class);
    }
    None
}

/// Classify one call target.
///
/// Exhaustive over [`HirCallTarget`], so a new target kind must be classified
/// here — in the one place — rather than falling into a consumer's default,
/// which is how a target reaches five passes with five different verdicts.
pub fn resolve_target(program: &HirProgram, ctors: &CtorIndex, target: &HirCallTarget) -> CallEdge {
    match target {
        HirCallTarget::Function(_) | HirCallTarget::Method { .. } => {
            match program.resolve_call_fid(target) {
                Some(fid) => CallEdge::Body(fid),
                None => CallEdge::UnresolvedBody,
            }
        }
        HirCallTarget::Constructor(class) => ctors.edge(program, *class),
        HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } => CallEdge::TraitSlot {
            trait_id: *trait_id,
            method_index: *method_index,
        },
        HirCallTarget::Indirect(callee) => CallEdge::Opaque {
            fn_abi: indirect_fn_abi(callee),
        },
        HirCallTarget::Import(_) => CallEdge::Opaque { fn_abi: None },
        HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => CallEdge::Intrinsic,
    }
}

/// The ABI a call through `callee` goes through, when its type names one.
///
/// A function-typed value carries its own [`FunctionSig`], and what that says
/// is what the call *is*: no coercion crosses the two ABIs and the one cast
/// pair is `ptr ↔ thin fn`, so a value of the C ABI is a bare code address
/// however it was obtained. `None` when the callee's type is not a function
/// type at all — unknown, which a consumer reads conservatively.
fn indirect_fn_abi(callee: &HirExpr) -> Option<FnAbi> {
    match &callee.ty {
        HirType::Function(sig) => Some(sig.abi),
        _ => None,
    }
}

/// The constructor edge an allocation expression carries, if it is one.
///
/// `new T(args)` lowers to `HeapAlloc` / `StackAlloc` / `SharedAlloc` /
/// `ArenaAlloc`, never to a `HirCallTarget::Constructor`, so a walk that only
/// inspects `Call` nodes misses the ctor body entirely. The alloc-variant set
/// lives once in [`HirExpr::allocation_ctor_type`], in lock-step with
/// `alloc_tier`, so a new allocation kind cannot silently drop the edge.
pub(crate) fn resolve_alloc(
    program: &HirProgram,
    ctors: &CtorIndex,
    expr: &HirExpr,
) -> Option<CallEdge> {
    // The constructor sema resolved for this site, when it stamped one: a class
    // may declare several, and the edge must reach the one the site runs —
    // resolving by class would reach the first, missing a throwing constructor
    // behind it. A class with no constructor of its own carries no stamp, and
    // falls back to the class-level (ancestor) edge.
    if let Some(fid) = expr.allocation_ctor_fid() {
        return Some(CallEdge::Body(fid));
    }
    expr.allocation_ctor_type()
        .map(|class| ctors.edge(program, class))
}

/// The argument-position shift a constructor edge applies.
///
/// A constructor's parameter 0 is the implicit receiver, and an allocation
/// node's `args` are the value arguments only — so the caller's argument `i`
/// lands on the callee's parameter `i + 1`. An explicit `Call` carries its
/// receiver in `args` already and shifts by 0.
///
/// Named here rather than spelled at its call site because an off-by-one
/// attributes a store to the wrong parameter, and the fix then has to be found
/// twice — `param::store_away` reads it for the allocation edge, and any pass
/// that later resolves one will need the same shift for the same reason.
pub const ALLOC_SELF_OFFSET: usize = 1;

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::{FnAbi, FunctionSig, HirType};

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::HirProgram;

    use super::*;

    /// A call through a function value carries the ABI its type names — the
    /// fact `may_throw` exempts a C one by, and the reason a Vulkan loader
    /// accessor stops marking its caller chain throwing.
    #[test]
    fn test_indirect_target_carries_the_callee_abi() {
        let program = HirProgram::new();
        let ctors = CtorIndex::build(&program);
        for abi in [FnAbi::C, FnAbi::Axle] {
            let callee = HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::Function(FunctionSig {
                    params: vec![HirType::I32],
                    return_type: Box::new(HirType::I32),
                    is_async: false,
                    is_variadic: false,
                    abi,
                }),
                HirExprKind::IntLiteral(0),
            );
            let target = HirCallTarget::Indirect(Box::new(callee));
            assert_eq!(
                resolve_target(&program, &ctors, &target),
                CallEdge::Opaque { fn_abi: Some(abi) },
                "the edge must say which ABI the call goes through"
            );
        }
    }

    /// A trait teardown runs whichever implementer the object names, so the
    /// graph must see every registered destructor in the closure — not one
    /// body, and not none. A class with no destructor contributes nothing.
    #[test]
    fn test_trait_teardown_edges_are_the_closures_destructors() {
        use axle_hir_core::ids::ParamId;
        use axle_hir_core::verdict::HirFunctionKind;

        use axle_hir::program::{HirFunction, HirTypeDef};

        fn class(program: &mut HirProgram, name: &str) -> TypeId {
            program.push_type(HirTypeDef::Class {
                name: name.to_string(),
                base: None,
                traits: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                span: Span::dummy(),
                facts: Default::default(),
            })
        }
        fn dtor(program: &mut HirProgram, class: TypeId) -> FunctionId {
            let name = format!("{}::__dtor", program.type_def(class).name());
            program.push_function(HirFunction {
                name,
                kind: HirFunctionKind::Destructor {
                    class,
                    self_param: ParamId::new(0),
                },
                ..Default::default()
            })
        }

        let mut program = HirProgram::new();
        let cell = program.push_type(HirTypeDef::Trait {
            name: "Cell".to_string(),
            type_params: Vec::new(),
            methods: Vec::new(),
            extends: Vec::new(),
            span: Span::dummy(),
        });
        let big = class(&mut program, "Big");
        let plain = class(&mut program, "Plain");
        let big_dtor = dtor(&mut program, big);
        program.trait_impl_closure.insert(cell, vec![big, plain]);
        let dtors = DtorIndex::build(&program);
        let ptr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(cell),
            HirExprKind::SelfExpr,
        );

        assert_eq!(
            resolve_dispatch_cleanup_stmts(
                &program,
                &dtors,
                &HirStmtKind::DropTraitObject {
                    trait_id: cell,
                    ptr: ptr.clone(),
                    nullable: false,
                }
            ),
            vec![big_dtor]
        );
        assert_eq!(
            resolve_dispatch_cleanup_stmts(
                &program,
                &dtors,
                &HirStmtKind::FreeArray {
                    ptr,
                    element_cleanup: ArrayElementCleanup::TraitObject(cell),
                }
            ),
            vec![big_dtor]
        );
        // A single-body teardown is `resolve_cleanup_stmt`'s, not this door's.
        assert!(resolve_dispatch_cleanup_stmts(&program, &dtors, &HirStmtKind::Error).is_empty());
    }

    /// A callee whose type says nothing is unknown, never assumed C: reading a
    /// lost fact as "cannot throw" is the direction that swallows an exception.
    #[test]
    fn test_indirect_target_without_a_function_type_is_unknown() {
        let program = HirProgram::new();
        let ctors = CtorIndex::build(&program);
        let callee = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let target = HirCallTarget::Indirect(Box::new(callee));
        assert_eq!(
            resolve_target(&program, &ctors, &target),
            CallEdge::Opaque { fn_abi: None }
        );
    }
}
