//! The producer-side proof: what a launch's target hands back, and what a
//! handle-valued expression is made of.
//!
//! Entry: the program's callee facts, gathered once per pass.
//!
//! Exit: answers only — nothing here writes the HIR.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{DeclaredNativeResult, HirFunction, HirProgram};
use axle_hir::query::Probe;
use axle_hir::stmt::HirStmtKind;

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use super::future_fields::FutureFieldLaunches;

/// `true` when the value a launch resolves to may name storage one of its
/// arguments owns, so no argument is handed over to it — `fn child(h : Holder)
/// : Node { return h.n; }`. The result is read at its own type, so a `Future<T>`
/// is peeled to the `T` its awaiter sees.
///
/// `hands_over` is the call-side proof the result is fresh for its consumer
/// ([`ResultProofs::launched_hands_over`] at a call site, `hands_result_over` on
/// the callee's own signature). A value that names no storage, or a
/// strong-refcounted one carrying a count of its own, names nothing an argument
/// owns whatever the proof says. The predicate is the one decision the frame
/// and the caller must agree on: the caller withholds its release of what the
/// callee takes over, so reading it two ways frees one argument twice or leaks
/// it forever.
pub(crate) fn result_may_borrow_arguments(value_ty: &HirType, hands_over: bool) -> bool {
    let value = match value_ty.peel_nullable() {
        HirType::Future(inner) => inner.peel_nullable(),
        other => other,
    };
    value.can_carry_storage() && !value.is_strong_refcounted() && !hands_over
}

/// The per-callee verdicts a launch's proof reads, by `FunctionId.0`, built
/// once per pass from whichever stage of the pipeline that pass sits in.
pub(crate) struct CalleeVerdicts {
    /// Callees proven to leave their caller the sole owner of what they return.
    sole_owner: HashSet<u32>,
    /// Bodiless functions declared to return a `Future` of a `string` or of a
    /// stdlib handle — values the runtime minted for the call.
    future_minters: HashSet<u32>,
    /// Functions whose body never hands a value back — no valued `return`,
    /// no tail — so a launch of one has nothing it could alias.
    no_value: HashSet<u32>,
    /// The `Future<T>` fields every store into which is a proven launch: what
    /// a handle read from a field is trusted under. Empty until
    /// [`Self::with_future_field_launches`] fills it, which proves nothing.
    future_fields: FutureFieldLaunches,
}

impl CalleeVerdicts {
    /// The verdicts, given the sole-owner set the calling pass proved.
    pub(crate) fn new(program: &HirProgram, sole_owner: HashSet<u32>) -> Self {
        let ids = |keep: &dyn Fn(&HirFunction) -> bool| {
            program
                .functions
                .iter()
                .filter(|f| keep(f))
                .map(|f| f.id.0)
                .collect()
        };
        Self {
            sole_owner,
            future_minters: ids(&|f| mints_owned_future(program, f)),
            no_value: ids(&never_returns_a_value),
            future_fields: FutureFieldLaunches::default(),
        }
    }

    /// These verdicts, plus the fact that a handle read from a `Future<T>` field
    /// resolves to a value its awaiter owns whenever every store into the field
    /// is a proven launch.
    ///
    /// The stores are judged under the verdicts as they stand, without the
    /// field fact, so a handle copied from one field into another is not
    /// proven. A pass whose frame and caller must agree on a field's await
    /// builds its verdicts through this, so they read one answer.
    pub(crate) fn with_future_field_launches(
        mut self,
        program: &HirProgram,
        ownership: &OwnershipFacts,
        strings: &OwnedStringProducers,
    ) -> Self {
        let proofs = ResultProofs {
            ownership,
            strings,
            callees: &self,
        };
        self.future_fields = FutureFieldLaunches::compute(program, proofs);
        self
    }

    /// The verdicts read off the `returns_fresh_alloc` stamps `drop_insertion`
    /// leaves — for a pass that runs after it.
    pub(crate) fn from_stamps(program: &HirProgram) -> Self {
        let sole_owner = program
            .functions
            .iter()
            .filter(|f| *f.returns_fresh_alloc)
            .map(|f| f.id.0)
            .collect();
        Self::new(program, sole_owner)
    }
}

/// `true` for a bodiless function whose declared `Future<T>` hands its awaiter
/// a `T` the runtime minted: a `string` or a stdlib handle.
fn mints_owned_future(program: &HirProgram, f: &HirFunction) -> bool {
    let minted = program.declared_native_result(f.id) == DeclaredNativeResult::Minted;
    if !f.is_native || !minted {
        return false;
    }
    let HirType::Future(value) = f.return_type.peel_nullable() else {
        return false;
    };
    let value = value.peel_nullable();
    matches!(value, HirType::String)
        || value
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
        sole_owner: HashSet<u32>,
    ) -> Self {
        let strings = OwnedStringProducers::build(program);
        let callees = CalleeVerdicts::new(program, sole_owner)
            .with_future_field_launches(program, ownership, &strings);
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
        ResultProofs {
            ownership,
            strings: &self.strings,
            callees: &self.callees,
        }
    }
}

/// What a launch's proof is read from (CONV-014).
#[derive(Clone, Copy)]
pub(crate) struct ResultProofs<'a> {
    /// Call-target resolution.
    pub(crate) ownership: &'a OwnershipFacts,
    /// The callees proven to hand back a fresh `string`.
    pub(crate) strings: &'a OwnedStringProducers,
    /// The per-callee verdicts for every other value.
    pub(crate) callees: &'a CalleeVerdicts,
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

    /// `true` when the call a launch runs — `spawn`'s `call` — hands the value
    /// it returns to the handle's consumer.
    ///
    /// A machine target types as `Future<T>`, and the proof is about its
    /// `T`. Once machine lowering has replaced the call with a `CoroCreate`, the
    /// function's proof was erased with its signature, so nothing is proven.
    pub(crate) fn launched_hands_over(&self, launched: &HirExpr) -> bool {
        match &launched.kind {
            HirExprKind::Call(call) => {
                let value_ty = match launched.ty.peel_nullable() {
                    HirType::Future(value) => value.as_ref(),
                    other => other,
                };
                self.call_hands_over(&call.target, value_ty)
            }
            HirExprKind::CoroCreate(_) => false,
            // `spawn new T(args)`: the object is allocated by the launch.
            _ => launched.allocation_ctor_type().is_some(),
        }
    }

    /// `true` when the value `launched` resolves to may name storage one of its
    /// arguments owns: [`result_may_borrow_arguments`] at the launch's own
    /// result type and the proof it hands a fresh value over.
    pub(crate) fn result_may_borrow_arguments(&self, launched: &HirExpr) -> bool {
        result_may_borrow_arguments(&launched.ty, self.launched_hands_over(launched))
    }

    /// `true` when a call typed `Future<value_ty>` hands its awaiter the value.
    fn future_call_hands_over(&self, target: &HirCallTarget, value_ty: &HirType) -> bool {
        let minted = self
            .ownership
            .resolve(target)
            .is_some_and(|fid| self.callees.future_minters.contains(&fid));
        minted || self.call_hands_over(target, value_ty)
    }

    /// Fold what `expr` is made of into `out`: the launches it performs and
    /// the locals whose handles it reads.
    pub(super) fn summarise(&self, expr: &HirExpr, out: &mut HandleSources) {
        let leaf = expr.peel_transparent();
        match &leaf.kind {
            HirExprKind::Spawn(spawn) => {
                out.launches_proven &=
                    spawn.runtime.is_pooled() && self.launched_hands_over(&spawn.call);
            }
            HirExprKind::Call(call) => match leaf.ty.peel_nullable() {
                HirType::Future(value) => {
                    out.launches_proven &= self.future_call_hands_over(&call.target, value);
                }
                _ => out.launches_proven = false,
            },
            HirExprKind::JoinCreate(join) => self.summarise(&join.futures, out),
            HirExprKind::ArrayConcat { segments, .. } => {
                for segment in segments {
                    self.summarise(segment.inner(), out);
                }
            }
            HirExprKind::ArrayInit(elements) | HirExprKind::HeapArrayInit { elements, .. } => {
                for element in elements {
                    self.summarise(element, out);
                }
            }
            HirExprKind::Index(index) => self.summarise(&index.receiver, out),
            HirExprKind::Local(local) => out.locals.push(*local),
            // A handle held in a field is the one its stores put there.
            HirExprKind::Field(field) => {
                out.launches_proven &= self.callees.future_fields.proven(field);
            }
            // A fresh buffer holds no handle until a store, recorded on its own.
            HirExprKind::NewArray(_) => {}
            // A handle from anywhere else — a parameter, a call that returns
            // one — names no launch this function can see.
            HirExprKind::Prefetch(_)
            | HirExprKind::Param(_)
            | HirExprKind::SelfExpr
            | HirExprKind::SafeField(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::Unary(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Cast(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Closure(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::Block(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. } => out.launches_proven = false,
        }
    }
}

/// What a handle-valued expression is made of.
#[derive(Debug)]
pub(super) struct HandleSources {
    /// Every launch it performs is proven to hand its value over.
    pub(super) launches_proven: bool,
    /// The locals whose handles it reads.
    pub(super) locals: Vec<LocalId>,
}

impl Default for HandleSources {
    fn default() -> Self {
        Self {
            launches_proven: true,
            locals: Vec::new(),
        }
    }
}
