//! What a function must look like for its returned allocation to be spliced
//! into the binding that calls it, and the refusal filed against each one that
//! almost does.
//!
//! Entry: a function of the program. Exit: a [`Factory`] when its body is one of
//! the two shapes below, `None` otherwise. The shape test is silent: a function
//! that is not remotely a factory is not a refused opportunity, and a verdict
//! for each would bury the refusals someone asked about. Past it, every refusal
//! names a premise a reader can supply and is filed against the function
//! (`axle_why fn:<name>` matches either anchor).
//!
//! | Shape | Body | At the call site |
//! |---|---|---|
//! | [`FactoryShape::Returned`] | `let k = <value>;` ... `return new T(args);` | the `let`s, renamed, then `let x = new T(args)` |
//! | [`FactoryShape::Built`] | `let out = new T(args);` calls lending `out` ... `return out;` | `let x = new T(args)`, then the calls on `x` |
//!
//! Both rest on one licence: the splice invents **no ownership edge**. The caller
//! of `let x = f(..)` already owns what `f` returns, and everything the body does
//! to the object before returning it is either a scalar computation or a call
//! that keeps nothing of it ([`OwnershipFacts::lends_arg`]). An `own` parameter,
//! a body that can raise, a binding holding storage and a call that parks the
//! object all break it, and each is refused.

use std::cell::OnceCell;

use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::query::CarriedFloatMode;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::ownership::retention::OwnershipFacts;

/// One function the splice may open.
pub(super) struct Factory {
    /// Parameter count. A call supplying fewer arguments is refused, so every
    /// `Param` the body references is covered by the substitution.
    pub arity: usize,
    /// The position among the arguments that `self` reads, for an instance
    /// method; `None` for a free function and a static method.
    pub receiver_at: Option<usize>,
    /// The float mode the body has to be emitted under.
    pub float_mode: CarriedFloatMode,
    /// What the body does.
    pub shape: FactoryShape,
}

/// The two bodies the splice understands.
pub(super) enum FactoryShape {
    /// Scalar bindings, then a returned allocation.
    Returned(ReturnedAllocation),
    /// An allocation bound to a local, lent to calls, then returned.
    Built(BuiltObject),
}

/// `let k = <value>; ... return new T(args);`.
pub(super) struct ReturnedAllocation {
    /// The bindings ahead of the return, in order. Each is a `VariableDecl`, which
    /// is what lets the call site pair one fresh local with each.
    pub prefix: Vec<HirStmt>,
    /// The returned allocation, cloned per splice.
    pub alloc: HirExpr,
}

/// `let out = new T(args); <calls lending out>; return out;`.
pub(super) struct BuiltObject {
    /// The local the body names its object by; the caller's binding takes its
    /// place.
    pub out: LocalId,
    /// The allocation `out` is bound to.
    pub init: HirExpr,
    /// The calls between the allocation and the return, each an expression
    /// statement.
    pub lending: Vec<HirStmt>,
}

/// The program's ownership facts, built the first time a body asks for them: a
/// program with no builder-shaped function never pays for the table.
pub(super) struct LazyFacts<'p> {
    program: &'p HirProgram,
    facts: OnceCell<OwnershipFacts>,
}

impl<'p> LazyFacts<'p> {
    /// Facts over `program`, not yet built.
    pub(super) fn over(program: &'p HirProgram) -> Self {
        Self {
            program,
            facts: OnceCell::new(),
        }
    }

    fn get(&self) -> &OwnershipFacts {
        self.facts
            .get_or_init(|| OwnershipFacts::build(self.program))
    }
}

/// Where a callee's receiver sits, as far as the splice can map it.
enum ReceiverSlot {
    /// No receiver: a free function or a static method.
    Absent,
    /// The first parameter of a class method.
    First,
    /// A receiver the substitution cannot map: a value type's, which is passed
    /// by address, or one that is not the first parameter.
    Unsupported,
}

impl Factory {
    /// The factory `f` is, when its body is one the splice may open.
    pub(super) fn of(program: &HirProgram, facts: &LazyFacts<'_>, f: &HirFunction) -> Option<Self> {
        if !f.may_be_spliced_into_call_site() || f.body.result.is_some() {
            return None;
        }
        let (last, steps) = f.body.stmts.split_last()?;
        let HirStmtKind::Return(Some(returned)) = &last.kind else {
            return None;
        };
        let receiver_at = match ReceiverSlot::of(program, f) {
            ReceiverSlot::Absent => None,
            ReceiverSlot::First => Some(0),
            ReceiverSlot::Unsupported => return None,
        };
        let shape = match &returned.kind {
            HirExprKind::Local(out) => built_object(program, facts, f, steps, *out)?,
            _ => returned_allocation(program, f, steps, returned)?,
        };
        Some(Factory {
            arity: f.params.len(),
            receiver_at,
            float_mode: f.carried_float_mode(),
            shape,
        })
    }

    /// How each argument of the call at `node` reaches the spliced body, or
    /// `None`, with the refusal filed against the call, when the call side
    /// does not admit the splice.
    pub(super) fn passing(
        &self,
        node: HirNodeId,
        args: &[HirExpr],
    ) -> Option<Vec<ArgumentPassing>> {
        let refusal = match args.len() < self.arity {
            true => Refusal {
                blocker: Blocker::CalleeIsNotAFactory,
                detail: "the call supplies fewer arguments than the callee takes",
            },
            false => match args
                .iter()
                .map(ArgumentPassing::of)
                .collect::<Option<Vec<_>>>()
            {
                Some(passing) => return Some(passing),
                None => Refusal {
                    blocker: Blocker::ArgumentNotDuplicable,
                    detail: "an argument is neither a plain value nor a read the call \
                             can evaluate once into a name",
                },
            },
        };
        refusal.file(Anchor::Call(node));
        None
    }
}

/// How one caller argument reaches the body the splice opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ArgumentPassing {
    /// Copied into every position the body reads it, and dropped where the body
    /// reads none: a value safe to evaluate any number of times.
    Copied,
    /// Evaluated once, ahead of the body, into a fresh name of the caller that
    /// the body then reads: what the call itself does with an argument.
    Bound,
}

impl ArgumentPassing {
    /// How `arg` is passed, `None` when it can be neither.
    ///
    /// A bound argument only reads (a name, a field down a chain of names,
    /// arithmetic), so evaluating it ahead of the body changes no order a
    /// reader could see. Its name holds a scalar or a reference to a class
    /// object, never storage it would owe a release for: the object's owner
    /// keeps it, as it does across the call.
    fn of(arg: &HirExpr) -> Option<Self> {
        let bindable = arg.ty.is_value_primitive() || arg.ty.is_class_reference();
        match (
            arg.is_duplicable_operand(),
            arg.is_relocatable_operand() && bindable,
        ) {
            (true, _) => Some(ArgumentPassing::Copied),
            (false, true) => Some(ArgumentPassing::Bound),
            (false, false) => None,
        }
    }
}

impl ReceiverSlot {
    /// Where `f`'s receiver sits, as far as the splice can map it.
    fn of(program: &HirProgram, f: &HirFunction) -> Self {
        let Some(receiver) = f.receiver_param() else {
            return ReceiverSlot::Absent;
        };
        let on_a_class = match f.kind {
            HirFunctionKind::Method { class, .. } => {
                matches!(program.try_type_def(class), Some(HirTypeDef::Class { .. }))
            }
            HirFunctionKind::Free
            | HirFunctionKind::StaticMethod { .. }
            | HirFunctionKind::Constructor { .. }
            | HirFunctionKind::Destructor { .. } => false,
        };
        let first = f.params.first().is_some_and(|param| param.id == receiver);
        match on_a_class && first {
            true => ReceiverSlot::First,
            false => ReceiverSlot::Unsupported,
        }
    }
}

/// What a refusal is filed against: the function it reads, or the call site.
#[derive(Clone, Copy)]
enum Anchor {
    Function(FunctionId),
    Call(HirNodeId),
}

/// Why a function or a call site is not spliced, as the decision journal
/// files it.
#[derive(Clone, Copy)]
struct Refusal {
    blocker: Blocker,
    detail: &'static str,
}

impl Refusal {
    /// File this refusal against `anchor`.
    fn file(self, anchor: Anchor) {
        let (function, node) = match anchor {
            Anchor::Function(function) => (Some(function), None),
            Anchor::Call(node) => (None, Some(node)),
        };
        record(move || Decision {
            pass: "factory_inline",
            function,
            node,
            subject: Subject::Inline,
            outcome: Outcome::Declined(self.blocker),
            detail: self.detail.into(),
        });
    }

    /// The premise both shapes rest on: the caller owns what the body hands
    /// back, and no parameter moves its argument into the body. A borrow handed
    /// back would invent the ownership edge the pass claims not to invent; an
    /// `own` parameter's move would land in the caller's scope.
    fn of_ownership(f: &HirFunction, handed_back: &HirType) -> Option<Self> {
        let owned = matches!(handed_back, HirType::HeapOwned(_));
        match (owned, f.has_own_parameter()) {
            (false, _) => Some(Refusal {
                blocker: Blocker::CalleeIsNotAFactory,
                detail: "the allocation the body hands back is not owned by the caller",
            }),
            (true, true) => Some(Refusal {
                blocker: Blocker::ParameterOwnsItsArgument,
                detail: "an `own` parameter moves its argument, and the move would \
                         land in the caller's scope",
            }),
            (true, false) => None,
        }
    }

    /// The allocation must read nothing but values that move with it and the
    /// bindings ahead of it.
    fn of_allocation_args(args: &[HirExpr], readable: &[LocalId]) -> Option<Self> {
        match args.iter().all(|arg| arg.is_relocatable_over(readable)) {
            true => None,
            false => Some(Refusal {
                blocker: Blocker::ArgumentNotDuplicable,
                detail: "the allocation reads an argument that is not a plain value",
            }),
        }
    }
}

/// The body `target` names, when the program holds it and a call to it can
/// only return.
fn plain_callee<'p>(program: &'p HirProgram, target: &HirCallTarget) -> Option<&'p HirFunction> {
    let callee = program.function(program.resolve_call_fid(target)?);
    (!callee.may_raise_or_suspend()).then_some(callee)
}

/// A binding ahead of the allocation: a scalar, computed from relocatable
/// operands or by a plain call over them.
fn binding_is_movable(program: &HirProgram, decl: &HirVariableDecl, declared: &[LocalId]) -> bool {
    let Some(init) = &decl.init else {
        return false;
    };
    if !decl.ty.is_value_primitive() {
        return false;
    }
    if init.is_relocatable_over(declared) {
        return true;
    }
    let HirExprKind::Call(call) = &init.kind else {
        return false;
    };
    let callee_moves_nothing =
        plain_callee(program, &call.target).is_some_and(|callee| !callee.has_own_parameter());
    callee_moves_nothing
        && call
            .args
            .iter()
            .all(|arg| arg.is_relocatable_over(declared))
}

fn returned_allocation(
    program: &HirProgram,
    f: &HirFunction,
    steps: &[HirStmt],
    returned: &HirExpr,
) -> Option<FactoryShape> {
    let HirExprKind::HeapAlloc(alloc) = &returned.kind else {
        return None;
    };
    let bindings: Vec<&HirVariableDecl> = steps
        .iter()
        .map(HirStmt::as_variable_decl)
        .collect::<Option<Vec<_>>>()?;
    let anchor = Anchor::Function(f.id);
    if let Some(refusal) = Refusal::of_ownership(f, &returned.ty) {
        refusal.file(anchor);
        return None;
    }
    let mut declared: Vec<LocalId> = Vec::new();
    for decl in bindings {
        if !binding_is_movable(program, decl, &declared) {
            let refusal = Refusal {
                blocker: Blocker::CalleeIsNotAFactory,
                detail: "a binding ahead of the allocation is not a scalar computed from \
                         plain values or by a call that cannot raise",
            };
            refusal.file(anchor);
            return None;
        }
        declared.push(decl.local);
    }
    if let Some(refusal) = Refusal::of_allocation_args(&alloc.args, &declared) {
        refusal.file(anchor);
        return None;
    }
    Some(FactoryShape::Returned(ReturnedAllocation {
        prefix: steps.to_vec(),
        alloc: returned.clone(),
    }))
}

fn built_object(
    program: &HirProgram,
    facts: &LazyFacts<'_>,
    f: &HirFunction,
    steps: &[HirStmt],
    out: LocalId,
) -> Option<FactoryShape> {
    let (first, lending) = steps.split_first()?;
    let decl = first.as_variable_decl().filter(|decl| decl.local == out)?;
    let init = decl.init.as_ref()?;
    let HirExprKind::HeapAlloc(alloc) = &init.kind else {
        return None;
    };
    let anchor = Anchor::Function(f.id);
    let refusal = Refusal::of_ownership(f, &init.ty)
        .or_else(|| Refusal::of_allocation_args(&alloc.args, &[]));
    if let Some(refusal) = refusal {
        refusal.file(anchor);
        return None;
    }
    let lends_throughout = lending
        .iter()
        .all(|step| lends_object(program, facts, step, out));
    if !lends_throughout {
        let refusal = Refusal {
            blocker: Blocker::CalleeIsNotAFactory,
            detail: "a statement after the allocation is not a call that only lends the object",
        };
        refusal.file(anchor);
        return None;
    }
    Some(FactoryShape::Built(BuiltObject {
        out,
        init: init.clone(),
        lending: lending.to_vec(),
    }))
}

/// `true` when `step` is a call to a body that can only return, hands the
/// object `out` only to parameters that keep nothing of it, and reads nothing
/// else of `out`.
///
/// Which way it errs: a wrong `true` splices a body whose object is parked past
/// the call, and the caller's frame then holds an address a longer-lived name
/// keeps; every unresolved callee and every call the facts cannot place answers
/// `false`.
fn lends_object(program: &HirProgram, facts: &LazyFacts<'_>, step: &HirStmt, out: LocalId) -> bool {
    let HirStmtKind::Expression(expr) = &step.kind else {
        return false;
    };
    let HirExprKind::Call(call) = &expr.kind else {
        return false;
    };
    if plain_callee(program, &call.target).is_none() {
        return false;
    }
    call.args
        .iter()
        .enumerate()
        .all(|(position, arg)| match arg.reads_local() == Some(out) {
            true => facts.get().lends_arg(&call.target, position, &expr.ty),
            false => arg.is_relocatable_over(&[]),
        })
}
