//! The producer-side proof: what a launch's target hands back.
//!
//! Entry: the program's callee facts, gathered once per pass.
//!
//! Exit: answers only — nothing here writes the HIR.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{DeclaredNativeResult, HirFunction, HirProgram};
use axle_hir::query::Probe;
use axle_hir::stmt::HirStmtKind;

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::{OwnedStringProducers, ProvenStrings};

use super::future_fields::FutureFieldLaunches;
use super::launchers::launchers;

/// Who releases the value a call or a launch resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResultOwner {
    /// Its consumer, alone: the callee is proven to hand it over.
    Consumer,
    /// Nothing proves it. The value may name storage its real owner releases
    /// (`return h.n;`), so whoever reads this leaves it alone, which leaks.
    Unproven,
}

impl ResultOwner {
    pub(crate) fn consumer_when(proven: bool) -> Self {
        match proven {
            true => ResultOwner::Consumer,
            false => ResultOwner::Unproven,
        }
    }

    /// The owner of the value `f` returns: [`ResultProofs::call_hands_over`] asked
    /// of the function itself, for machine lowering, which reads the stamps before
    /// it replaces the signature they are on.
    ///
    /// The two must agree. The frame releases the arguments its result cannot
    /// name, and the caller withholds the same ones.
    pub(crate) fn of_returned_value(f: &HirFunction) -> Self {
        let value = f.return_type.peel_nullable();
        let proven = value.is_strong_refcounted()
            || never_returns_a_value(f)
            || match value {
                HirType::String => f.returns_owned_string,
                _ => f.returned_storage.caller_solely_owns(),
            };
        ResultOwner::consumer_when(proven)
    }
}

/// `true` when the value a launch resolves to may name storage one of its
/// arguments owns, so no argument is handed over to it — `fn child(h : Holder)
/// : Node { return h.n; }`. The result is read at its own type, so a `Future<T>`
/// is peeled to the `T` its awaiter sees.
///
/// A value that names no storage, or a strong-refcounted one carrying a count of
/// its own, names nothing an argument owns whoever `owner` is. The predicate is
/// the one decision the frame and the caller must agree on: the caller withholds
/// its release of what the callee takes over, so reading it two ways frees one
/// argument twice or leaks it forever.
pub(crate) fn result_may_borrow_arguments(value_ty: &HirType, owner: ResultOwner) -> bool {
    let value = value_ty.peel_nullable().awaited_value().peel_nullable();
    value.can_carry_storage()
        && !value.is_strong_refcounted()
        && match owner {
            ResultOwner::Consumer => false,
            ResultOwner::Unproven => true,
        }
}

/// The per-callee verdicts a launch's proof reads, by `FunctionId`, built
/// once per pass from whichever stage of the pipeline that pass sits in.
pub(crate) struct CalleeVerdicts {
    /// Callees proven to leave their caller the sole owner of what they return.
    sole_owner: HashSet<FunctionId>,
    /// Bodiless functions declared to return a `Future` of a stdlib handle, a
    /// value the runtime minted for the call. A `Future<string>` is a producer of
    /// [`ProvenStrings`].
    future_minters: HashSet<FunctionId>,
    /// Functions whose body never hands a value back — no valued `return`,
    /// no tail — so a launch of one has nothing it could alias.
    no_value: HashSet<FunctionId>,
    /// The functions returning an array of proven launches: what a handle read from
    /// such an array is trusted under. Empty, which proves nothing, until
    /// [`Self::followed_across_functions`] fills it.
    launchers: HashSet<FunctionId>,
    /// The `Future<T>` fields every store into which is a proven launch: what
    /// a handle read from a field is trusted under. Filled with [`Self::launchers`].
    pub(super) future_fields: FutureFieldLaunches,
}

impl CalleeVerdicts {
    /// The verdicts, given the sole-owner set the calling pass proved.
    pub(crate) fn new(program: &HirProgram, sole_owner: HashSet<FunctionId>) -> Self {
        Self {
            sole_owner,
            future_minters: program
                .function_ids_where(|f| mints_future_handle(program, f))
                .collect(),
            no_value: program.function_ids_where(never_returns_a_value).collect(),
            launchers: HashSet::new(),
            future_fields: FutureFieldLaunches::default(),
        }
    }

    /// These verdicts, plus the two facts that follow a handle out of the function
    /// that launched it: the functions that return an array of them, then the fields
    /// that hold one.
    ///
    /// Each is judged without the field fact, so a handle a field gave out is
    /// proven neither through a second field nor through the function that reads
    /// it. A pass whose frame and caller must agree on an await builds its verdicts
    /// through this, so they read one answer.
    fn followed_across_functions(
        mut self,
        program: &HirProgram,
        ownership: &OwnershipFacts,
        strings: &OwnedStringProducers,
    ) -> Self {
        let strings = strings.proven();
        self.launchers = launchers(program, self.proofs(ownership, strings));
        self.future_fields = FutureFieldLaunches::compute(program, self.proofs(ownership, strings));
        self
    }

    /// The proofs a launch is judged under, `strings` naming the callees that hand back a
    /// fresh text.
    pub(crate) fn proofs<'a>(
        &'a self,
        ownership: &'a OwnershipFacts,
        strings: ProvenStrings<'a>,
    ) -> ResultProofs<'a> {
        ResultProofs {
            ownership,
            strings,
            callees: self,
            launchers: &self.launchers,
        }
    }

    /// `true` when `function` is proven to leave its caller the sole owner of
    /// what it returns.
    pub(crate) fn leaves_a_sole_owner(&self, function: FunctionId) -> bool {
        self.sole_owner.contains(&function)
    }

    /// The verdicts read off the `returned_storage` stamps `drop_insertion`
    /// leaves — for a pass that runs after it.
    pub(crate) fn from_stamps(program: &HirProgram) -> Self {
        let sole_owner = program
            .function_ids_where(|f| f.returned_storage.caller_solely_owns())
            .collect();
        Self::new(program, sole_owner)
    }
}

/// `true` for a bodiless function whose declared `Future<T>` hands its awaiter
/// a stdlib handle the runtime minted.
fn mints_future_handle(program: &HirProgram, f: &HirFunction) -> bool {
    let minted = program.declared_native_result(f.id) == DeclaredNativeResult::Minted;
    if !f.is_native || !minted {
        return false;
    }
    let Some(value) = f.return_type.peel_nullable().future_value() else {
        return false;
    };
    value
        .peel_nullable()
        .sole_owned_class_id()
        .is_some_and(|class| program.stdlib_handle_classes.contains(&class))
}

/// `true` for a function with a body that never hands a value back: no
/// `return` carrying one, anywhere, and no tail. Its caller never receives a
/// value — the function throws or never ends — so what it would have handed
/// over cannot alias anything.
///
/// A bodiless declaration and a lowered coroutine (whose machine returns resume
/// codes) are not asked.
fn never_returns_a_value(f: &HirFunction) -> bool {
    if f.is_native || f.machine_frame().is_some() || f.body.stmts.is_empty() {
        return false;
    }
    let hands_a_value_back = f.body.any_node(
        |stmt| match matches!(stmt.kind, HirStmtKind::Return(Some(_))) {
            true => Probe::Found,
            false => Probe::Descend,
        },
        |_| Probe::Descend,
    );
    f.body.result.is_none() && !hands_a_value_back
}

/// The two callee tables a [`ResultProofs`] reads, for the pass that owns them.
pub(crate) struct ResultFacts {
    /// The callees proven to hand back a fresh `string`.
    pub(crate) strings: OwnedStringProducers,
    /// The per-callee verdicts for every other value.
    pub(crate) callees: CalleeVerdicts,
}

impl ResultFacts {
    /// The tables under the sole-owner set the calling pass proved.
    pub(crate) fn proving(
        program: &HirProgram,
        ownership: &OwnershipFacts,
        sole_owner: HashSet<FunctionId>,
    ) -> Self {
        let strings = OwnedStringProducers::build(program);
        let callees = CalleeVerdicts::new(program, sole_owner)
            .followed_across_functions(program, ownership, &strings);
        Self { strings, callees }
    }

    /// The tables read off the stamps `drop_insertion` leaves, for a pass that
    /// runs after it.
    pub(crate) fn from_stamps(program: &HirProgram) -> Self {
        Self {
            strings: OwnedStringProducers::build(program),
            callees: CalleeVerdicts::from_stamps(program),
        }
    }

    pub(crate) fn proofs<'a>(&'a self, ownership: &'a OwnershipFacts) -> ResultProofs<'a> {
        self.callees.proofs(ownership, self.strings.proven())
    }
}

/// What a launch's proof is read from (CONV-014).
#[derive(Clone, Copy)]
pub(crate) struct ResultProofs<'a> {
    /// Call-target resolution.
    pub(crate) ownership: &'a OwnershipFacts,
    /// The callees proven to hand back a fresh `string`.
    pub(crate) strings: ProvenStrings<'a>,
    /// The per-callee verdicts for every other value.
    pub(crate) callees: &'a CalleeVerdicts,
    /// The functions returning an array of proven launches.
    pub(crate) launchers: &'a HashSet<FunctionId>,
}

impl ResultProofs<'_> {
    /// `true` when a call through `target` leaves its caller the sole owner of
    /// the `value_ty` it returns.
    pub(crate) fn call_hands_over(&self, target: &HirCallTarget, value_ty: &HirType) -> bool {
        let value_ty = value_ty.peel_nullable();
        if value_ty.is_strong_refcounted() {
            return true;
        }
        let resolved = self.ownership.resolve(target);
        if resolved.is_some_and(|fid| self.callees.no_value.contains(&fid)) {
            return true;
        }
        if matches!(value_ty, HirType::String) {
            return self.strings.call_returns_owned(target, self.ownership);
        }
        resolved.is_some_and(|fid| self.callees.sole_owner.contains(&fid))
    }

    /// Who releases what the call a launch runs — `spawn`'s `call` — returns.
    ///
    /// A machine target types as `Future<T>`, and the proof is about its
    /// `T`. Once machine lowering has replaced the call with a `CoroCreate`, the
    /// function's proof was erased with its signature, so nothing is proven.
    pub(crate) fn launched_result_owner(&self, launched: &HirExpr) -> ResultOwner {
        let proven = match &launched.kind {
            HirExprKind::Call(call) => {
                self.call_hands_over(&call.target, launched.ty.peel_nullable().awaited_value())
            }
            HirExprKind::CoroCreate(_) => false,
            // `spawn new T(args)`: the object is allocated by the launch.
            _ => launched.allocation_ctor_type().is_some(),
        };
        ResultOwner::consumer_when(proven)
    }

    /// `true` when the value `launched` resolves to may name storage one of its
    /// arguments owns: [`result_may_borrow_arguments`] at the launch's own
    /// result type and the proof it hands a fresh value over.
    pub(crate) fn result_may_borrow_arguments(&self, launched: &HirExpr) -> bool {
        result_may_borrow_arguments(&launched.ty, self.launched_result_owner(launched))
    }

    /// Who releases the value of the handle a call typed `Future<value_ty>` returns.
    pub(super) fn future_result_owner(
        &self,
        target: &HirCallTarget,
        value_ty: &HirType,
    ) -> ResultOwner {
        let minted = self
            .ownership
            .resolve(target)
            .is_some_and(|fid| self.callees.future_minters.contains(&fid));
        ResultOwner::consumer_when(minted || self.call_hands_over(target, value_ty))
    }

    /// The function `launched` calls, `None` for a constructor or a function value.
    pub(crate) fn function_called_by(&self, launched: &HirExpr) -> Option<FunctionId> {
        let HirExprKind::Call(call) = &launched.kind else {
            return None;
        };
        self.ownership.resolve(&call.target)
    }
}
