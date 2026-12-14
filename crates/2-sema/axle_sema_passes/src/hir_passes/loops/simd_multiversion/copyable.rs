//! Whether a function can have a second body at all, and which clause says it
//! cannot.
//!
//! Entry: one function of the program. Exit: [`Candidate::refusal`], the first
//! clause a copy of it would break, or nothing; [`Candidate::is_copyable`] is
//! that answer as a bool, and [`Candidate::has_narrow_signature`] is the
//! separate question of whether a switch can enter the copy.

use axle_common::{limits, OwnershipKind};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{HirFunctionKind, ParamPassing};

use axle_hir::program::{HirFunction, HirProgram};

/// The clause of [`Candidate::refusal`] that keeps a function from having a
/// second body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Uncopyable {
    /// A constructor or a destructor: tied to the object's lifecycle.
    Lifecycle,
    /// A method whose receiver is not its first parameter.
    ReceiverNotFirst,
    /// A native body: no HIR to copy.
    Native,
    /// An `extern "C"` export: the binary owes the outside world exactly one.
    CExport,
    /// An async function or its state machine.
    Async,
    /// A closure body, whose environment a second body would have to share.
    Closure,
    /// A template body, instantiated rather than emitted.
    TemplateBody,
    /// A body carried in from another crate's metadata.
    CarriedBody,
    /// A body that allocates in the arena: its frame protocol is one body's.
    ArenaFrame,
    /// A body that may throw: its exit protocol is one body's.
    MayThrow,
    /// A parameter the body owns would be handed over twice.
    OwnedParameter,
    /// A parameter passed by address: nothing lends a call built after the
    /// parameters were decided.
    AddressedParameter,
    /// A result that needs a release decision would be decided twice.
    ResultNeedsRelease,
    /// A body past [`limits::SIMD_MULTIVERSION_MAX_STMTS`]: the copy doubles it.
    TooLarge,
}

impl Uncopyable {
    /// What the journal says the clause is, in the program's own terms.
    pub(super) fn describe(self) -> &'static str {
        match self {
            Uncopyable::Lifecycle => "a constructor or a destructor stays a single body",
            Uncopyable::ReceiverNotFirst => "a method whose receiver is not its first parameter",
            Uncopyable::Native => "a native body has no HIR to copy",
            Uncopyable::CExport => "an `extern \"C\"` export is defined once",
            Uncopyable::Async => "an async function carries a state machine",
            Uncopyable::Closure => "a closure body shares its environment",
            Uncopyable::TemplateBody => "a template body is instantiated, not emitted",
            Uncopyable::CarriedBody => "a body carried in from another crate",
            Uncopyable::ArenaFrame => "the body allocates in the arena, whose frame is one body's",
            Uncopyable::MayThrow => "the body may throw, and its exit protocol is one body's",
            Uncopyable::OwnedParameter => "a parameter it owns would be handed over twice",
            Uncopyable::AddressedParameter => "a parameter passed by address cannot be forwarded",
            Uncopyable::ResultNeedsRelease => "the result needs a release decision",
            Uncopyable::TooLarge => "the body is past the size a copy doubles",
        }
    }
}

/// One function of the program, asked whether a copy of it can be made and
/// entered.
#[derive(Clone, Copy)]
pub(super) struct Candidate<'p> {
    pub(super) program: &'p HirProgram,
    pub(super) f: &'p HirFunction,
}

impl Candidate<'_> {
    /// Whether a second body of the function can exist at all.
    pub(super) fn is_copyable(self) -> bool {
        self.refusal().is_none()
    }

    /// The first clause that keeps the function from having a second body.
    ///
    /// A copy is entered by an ordinary call that passes every parameter on and
    /// hands back the answer, so a parameter it owned would be handed over twice
    /// and a result needing a release decision would be decided twice; a throwing
    /// body, an arena frame, an async state machine and a closure carry an exit
    /// protocol a second body would have to share. The program entry is copyable:
    /// its prologue runs before the switch, and its exit is the original's, which
    /// returns what the copy answered.
    pub(super) fn refusal(self) -> Option<Uncopyable> {
        let f = self.f;

        if let Some(kind) = self.unenterable_kind() {
            return Some(kind);
        }

        let clauses = [
            (f.is_native, Uncopyable::Native),
            (f.c_export, Uncopyable::CExport),
            (f.is_async || f.async_frame.is_some(), Uncopyable::Async),
            (f.closure_env.is_some(), Uncopyable::Closure),
            (f.is_template_body, Uncopyable::TemplateBody),
            (f.carried_body, Uncopyable::CarriedBody),
            (f.uses_arena, Uncopyable::ArenaFrame),
            (f.may_throw(), Uncopyable::MayThrow),
            (
                f.params.iter().any(|p| p.ownership == OwnershipKind::Owned),
                Uncopyable::OwnedParameter,
            ),
            // A by-address slot holds the caller's pointer, and the switch
            // forwards a bare parameter: nothing lends a call synthesized after
            // `param_passing`.
            (
                f.params
                    .iter()
                    .any(|p| p.passing == ParamPassing::ByAddress),
                Uncopyable::AddressedParameter,
            ),
        ];

        // Asked last and lazily: the size walk and the result's teardown are the
        // dear questions, and a body a cheap clause already refuses never pays them.
        clauses
            .into_iter()
            .find_map(|(broken, clause)| broken.then_some(clause))
            .or_else(|| (!self.result_needs_no_release()).then_some(Uncopyable::ResultNeedsRelease))
            .or_else(|| {
                (f.body.stmt_count() > limits::SIMD_MULTIVERSION_MAX_STMTS)
                    .then_some(Uncopyable::TooLarge)
            })
    }

    /// A free function, a static method, or a method whose receiver is its first
    /// parameter: the copy is a free function that keeps the receiver's ABI
    /// (`self_abi`), the shape `branch_outline` gives a method's moved tail, so the
    /// switch passes the receiver on as its first argument. A constructor and a
    /// destructor are tied to the object's lifecycle and stay single.
    fn unenterable_kind(self) -> Option<Uncopyable> {
        let f = self.f;

        match f.kind {
            HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. } => None,
            HirFunctionKind::Method { self_param, .. } => {
                match f.params.first().is_some_and(|p| p.id == self_param) {
                    true => None,
                    false => Some(Uncopyable::ReceiverNotFirst),
                }
            }
            HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. } => {
                Some(Uncopyable::Lifecycle)
            }
        }
    }

    /// A result the switch can hand back as it is: nothing, a `bool`, a number, a
    /// vector, or a value with no teardown (a struct of numbers, a nullable over
    /// one), whose copy duplicates nothing anyone must release. A result carrying
    /// a wide vector is still refused, by [`Self::has_narrow_signature`].
    fn result_needs_no_release(self) -> bool {
        let ty = &self.f.return_type;
        matches!(ty, HirType::Unit | HirType::Bool | HirType::Vec { .. })
            || ty.is_numeric()
            || self.program.is_inert_value_ty(ty)
    }

    /// Whether the switch, a call from the build's level into the copy, can carry
    /// every parameter and the result in the same registers on both sides.
    pub(super) fn has_narrow_signature(self) -> bool {
        let Self { program, f } = self;
        !f.params.iter().any(|p| program.passes_wide_vector(&p.ty))
            && !program.passes_wide_vector(&f.return_type)
    }
}
