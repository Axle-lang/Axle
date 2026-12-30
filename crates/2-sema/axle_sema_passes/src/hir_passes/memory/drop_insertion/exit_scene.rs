//! The scene the exit-retention tests are staged in: callees with a stated
//! convention, optionally proven to mint a `string` or a scalar buffer, and the
//! calls an exit hands out.
//!
//! A scene answers the one question those tests ask — *which locals does an exit
//! handing out this expression keep?* — so each assertion reads as a sentence:
//! `scene.keeps(&call, ARGUMENT)`. The expressions a scene's calls are built
//! from need no scene: [`CallSketch`] stages a call, and
//! [`test_support::local_operand`] a local.

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, MethodId, ParamId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{HirAllocStrategy, RefcountAtomicity};

use axle_hir::expr::{
    CallEffect, HirArraySegment, HirCallExpr, HirCallTarget, HirExpr, HirExprKind,
};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use super::elements::fresh_arrays::FreshArrayProducers;
use super::elements::owned_array_producers::OwnedArrayProducers;
use super::test_support::owned_buffer;
use super::walk::exit_retention::ExitRetention;

/// The span every staged node carries: a scene is built from no source.
fn scene_span() -> Span {
    Span::new(0, 1)
}

/// The local every scene passes to its callee.
pub(super) const ARGUMENT: LocalId = LocalId::new(7);

/// A second local, for the shapes that name two.
pub(super) const SECOND_SOURCE: LocalId = LocalId::new(8);

/// The callee every call of a scene targets unless it says otherwise.
pub(super) const CALLEE: u32 = 0;

/// The callee a scene nests inside [`CALLEE`].
pub(super) const INNER_CALLEE: u32 = 1;

/// The class the scene's method calls dispatch through, and the method slot in
/// it that resolves to [`CALLEE`].
const METHOD_CLASS: u32 = 0;
const METHOD_SLOT: MethodId = MethodId::new(0);

/// The class of the by-value `User` result a scene can ask for.
const USER_CLASS: TypeId = TypeId::new(3);

/// The trait a scene's unresolvable call names: no table lists its methods.
const UNRESOLVED_TRAIT: TypeId = TypeId::new(3);

/// The nodes a scene mints for the expressions it builds. They sit above every
/// local the scene passes, so a node never shares an id with a local it names.
const CALL_NODE: HirNodeId = HirNodeId::new(900);
const CONCAT_NODE: HirNodeId = HirNodeId::new(901);
const BUFFER_LITERAL_NODE: HirNodeId = HirNodeId::new(902);

/// A staged program-level state for an exit: callee conventions and what is
/// proven about their results.
pub(super) struct ExitScene {
    conventions: Vec<Vec<OwnershipKind>>,
    method_table: Vec<Vec<FunctionId>>,
    facts: OwnershipFacts,
    strings: OwnedStringProducers,
    fresh_arrays: FreshArrayProducers,
    owned_arrays: OwnedArrayProducers,
}

impl ExitScene {
    /// No callee, nothing proven.
    pub(super) fn new() -> Self {
        Self {
            conventions: Vec::new(),
            method_table: Vec::new(),
            facts: OwnershipFacts::from_tables(Vec::new(), Vec::new()),
            strings: OwnedStringProducers::build(&HirProgram::new()),
            fresh_arrays: FreshArrayProducers::default(),
            owned_arrays: OwnedArrayProducers::default(),
        }
    }

    /// The next callee (ids count from [`CALLEE`]) takes `parameters`.
    pub(super) fn with_callee(mut self, parameters: &[OwnershipKind]) -> Self {
        self.conventions.push(parameters.to_vec());
        self.refresh_facts();
        self
    }

    /// Method [`METHOD_SLOT`] of class [`METHOD_CLASS`] resolves to
    /// [`CALLEE`], so a method call reaches the same convention a free call does.
    pub(super) fn with_method_resolving_to_the_callee(mut self) -> Self {
        self.method_table = vec![vec![FunctionId::new(CALLEE)]];
        self.refresh_facts();
        self
    }

    /// A native `string` shim is in the program: a callee proven to mint its
    /// result. Calls to [`CALLEE`] are not made to it by this alone.
    pub(super) fn with_string_producer(mut self) -> Self {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "Text.repeat".into(),
            is_native: true,
            return_type: HirType::String,
            ..Default::default()
        });
        self.strings = OwnedStringProducers::build(&program);
        self
    }

    /// [`CALLEE`] borrows one parameter and returns, on its one path, a scalar
    /// buffer built where it is returned.
    pub(super) fn with_callee_returning_a_new_scalar_buffer(mut self) -> Self {
        let buffer = Self::scalar_buffer();
        let literal = HirExpr::new(
            BUFFER_LITERAL_NODE,
            scene_span(),
            buffer.clone(),
            HirExprKind::ArrayInit(Vec::new()),
        );
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            id: FunctionId::new(CALLEE),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "h".into(),
                ty: owned_buffer(),
                ownership: OwnershipKind::Borrowed,
                span: scene_span(),
                ..Default::default()
            }],
            return_type: buffer,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(literal)),
                    scene_span(),
                )],
                scene_span(),
            ),
            ..Default::default()
        });
        self.facts = OwnershipFacts::build(&program);
        self.fresh_arrays = FreshArrayProducers::of(&program, &self.facts);
        self
    }

    /// The same scene without the proof that [`CALLEE`] builds a new buffer.
    pub(super) fn without_the_buffer_proof(mut self) -> Self {
        self.fresh_arrays = FreshArrayProducers::default();
        self
    }

    /// [`CALLEE`] is proven to hand back a fresh array whose live slots the
    /// caller alone owns.
    pub(super) fn with_callee_returning_an_owned_array(mut self) -> Self {
        self.owned_arrays = OwnedArrayProducers::with_proven(&[CALLEE]);
        self
    }

    /// A dynamic buffer of scalars.
    pub(super) fn scalar_buffer() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I8),
            size: ArraySize::Dynamic,
        }
    }

    /// A dynamic buffer of the by-value `User` class: the shape whose slots owe
    /// a per-element teardown.
    pub(super) fn owned_element_buffer() -> HirType {
        HirType::Array {
            elem: Box::new(Self::user_value()),
            size: ArraySize::Dynamic,
        }
    }

    /// A by-value `User`: storage the caller comes to own, which no scalar
    /// proof reaches.
    pub(super) fn user_value() -> HirType {
        HirType::User(USER_CLASS)
    }

    /// `[...a, ...b]`: a fresh buffer copied from each of `sources`.
    pub(super) fn spread_concat(sources: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            CONCAT_NODE,
            scene_span(),
            owned_buffer(),
            HirExprKind::ArrayConcat {
                segments: sources.into_iter().map(HirArraySegment::Spread).collect(),
                strategy: HirAllocStrategy::default(),
                copy_inc: None,
                atomicity: RefcountAtomicity::default(),
            },
        )
    }

    /// The locals an exit handing out `result` keeps, in id order.
    pub(super) fn retained_by(&self, result: &HirExpr) -> Vec<LocalId> {
        let retention = ExitRetention {
            facts: &self.facts,
            strings: &self.strings,
            fresh_arrays: &self.fresh_arrays,
            owned_arrays: &self.owned_arrays,
        };
        let mut kept: Vec<LocalId> = retention.locals_kept_by(result).into_iter().collect();
        kept.sort_unstable();
        kept
    }

    /// Whether an exit handing out `result` keeps `local` alive.
    pub(super) fn keeps(&self, result: &HirExpr, local: LocalId) -> bool {
        self.retained_by(result).contains(&local)
    }

    /// Whether an exit handing out `result` is free to release `local`.
    pub(super) fn releases(&self, result: &HirExpr, local: LocalId) -> bool {
        !self.keeps(result, local)
    }

    fn refresh_facts(&mut self) {
        self.facts =
            OwnershipFacts::from_tables(self.conventions.clone(), self.method_table.clone());
    }
}

/// A call under construction: its target and arguments, awaiting a result type.
pub(super) struct CallSketch {
    target: HirCallTarget,
    arguments: Vec<HirExpr>,
}

impl CallSketch {
    fn to(target: HirCallTarget) -> Self {
        Self {
            target,
            arguments: Vec::new(),
        }
    }

    /// A call to free function `callee`, still without arguments or a result type.
    pub(super) fn function(callee: u32) -> Self {
        Self::to(HirCallTarget::Function(FunctionId::new(callee)))
    }

    /// A call through method [`METHOD_SLOT`] of class [`METHOD_CLASS`].
    pub(super) fn method() -> Self {
        Self::to(HirCallTarget::Method {
            class: TypeId::new(METHOD_CLASS),
            method: METHOD_SLOT,
        })
    }

    /// A call to a trait method, which resolves to no signature.
    pub(super) fn unresolvable() -> Self {
        Self::to(HirCallTarget::TraitMethod {
            trait_id: UNRESOLVED_TRAIT,
            method_index: TraitMethodIndex::new(0),
        })
    }

    /// Pass `argument` next.
    pub(super) fn on(mut self, argument: HirExpr) -> Self {
        self.arguments.push(argument);
        self
    }

    /// The call, yielding `result`.
    pub(super) fn returning(self, result: HirType) -> HirExpr {
        HirExpr::new(
            CALL_NODE,
            scene_span(),
            result,
            HirExprKind::Call(HirCallExpr {
                target: self.target,
                args: self.arguments,
                callee_span: scene_span(),
                effect: CallEffect::default(),
            }),
        )
    }

    /// The call, yielding a dynamic buffer — storage the caller comes to own.
    pub(super) fn returning_a_buffer(self) -> HirExpr {
        self.returning(owned_buffer())
    }
}
