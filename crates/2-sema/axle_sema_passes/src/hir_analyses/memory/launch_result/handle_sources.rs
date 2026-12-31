//! What a handle-valued expression is made of: the launches it performs and the
//! locals it reads.
//!
//! Entry: one expression and the proofs its launches are judged under. Exit:
//! [`HandleSources`], which borrows nothing of the body.

use axle_hir_core::ids::{FunctionId, LocalId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind};

use super::proofs::{ResultOwner, ResultProofs};

/// One launch a handle may come from.
#[derive(Debug)]
pub(super) struct HandleLaunch {
    /// The function it runs, `None` when it names none.
    function: Option<FunctionId>,
    /// Who releases what it resolves to.
    owner: ResultOwner,
}

impl HandleLaunch {
    /// A launch made where this walk cannot look.
    const UNSEEN: Self = Self {
        function: None,
        owner: ResultOwner::Unproven,
    };
}

/// What a handle-valued expression is made of.
#[derive(Debug, Default)]
pub(super) struct HandleSources {
    /// Every launch it performs.
    launches: Vec<HandleLaunch>,
    /// The locals whose handles it reads.
    pub(super) locals: Vec<LocalId>,
}

impl HandleSources {
    /// `true` when every launch performed here hands its value to the consumer.
    pub(super) fn launches_proven(&self) -> bool {
        self.launches
            .iter()
            .all(|launch| launch.owner == ResultOwner::Consumer)
    }

    /// `true` when every launch performed here runs a function `accepts` takes.
    pub(super) fn launches_only(&self, accepts: impl Fn(FunctionId) -> bool) -> bool {
        self.launches
            .iter()
            .all(|launch| launch.function.is_some_and(&accepts))
    }
}

/// Where a value read as the handle of a join comes from.
pub(super) enum JoinSource {
    /// A `Future::all` written there.
    Minted,
    /// Whatever this local holds.
    Copied(LocalId),
    /// Anything else: a launch, a parameter, a field.
    Unknown,
}

impl JoinSource {
    #[allow(clippy::wildcard_enum_match_arm)] // every other form may be any handle
    pub(super) fn of(handle: &HirExpr) -> Self {
        match &handle.peel_transparent().kind {
            HirExprKind::JoinCreate(_) => Self::Minted,
            HirExprKind::Local(local) => Self::Copied(*local),
            _ => Self::Unknown,
        }
    }
}

impl ResultProofs<'_> {
    /// The launch behind the task, or the array of tasks, that `call` returns as a `returned`.
    fn launch_of_call(&self, call: &HirCallExpr, returned: &HirType) -> HandleLaunch {
        let function = self.ownership.resolve(&call.target);
        if let Some(value) = returned.peel_nullable().future_value() {
            return HandleLaunch {
                function,
                owner: self.future_result_owner(&call.target, value),
            };
        }
        // An array may hold the launches of several functions: it names none.
        let is_launcher = function.is_some_and(|function| self.launchers.contains(&function));
        HandleLaunch {
            function: None,
            owner: ResultOwner::consumer_when(is_launcher),
        }
    }

    /// Fold what `expr` is made of into `out`: the launches it performs and
    /// the locals whose handles it reads.
    pub(super) fn summarise(&self, expr: &HirExpr, out: &mut HandleSources) {
        let leaf = expr.peel_transparent();
        match &leaf.kind {
            HirExprKind::Spawn(spawn) => {
                let owner = match spawn.runtime.is_pooled() {
                    true => self.launched_result_owner(&spawn.call),
                    false => ResultOwner::Unproven,
                };
                out.launches.push(HandleLaunch {
                    function: self.function_called_by(&spawn.call),
                    owner,
                });
            }
            HirExprKind::Call(call) => out.launches.push(self.launch_of_call(call, &leaf.ty)),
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
            HirExprKind::Block(block) => match block.result.as_deref() {
                Some(yielded) => self.summarise(yielded, out),
                None => out.launches.push(HandleLaunch::UNSEEN),
            },
            // A handle held in a field is the one its stores put there.
            HirExprKind::Field(field) => out.launches.push(HandleLaunch {
                function: None,
                owner: ResultOwner::consumer_when(self.callees.future_fields.proven(field)),
            }),
            // A fresh buffer holds no handle until a store, recorded on its own, and `null`
            // names no task.
            HirExprKind::NewArray(_) | HirExprKind::NullLiteral => {}
            // A handle from anywhere else, such as a parameter, names no launch
            // this function can see.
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
            | HirExprKind::Global(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::AddrOf(_)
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
            | HirExprKind::EnumCtor { .. } => out.launches.push(HandleLaunch::UNSEEN),
        }
    }
}
