//! What [`OwnershipFacts`] answers about a call's **result**: which argument it
//! names, read off the callee's stamp.
//!
//! Entry: a call target and the per-function table the facts were built with.
//! Exit: one [`ResultAlias`]; a target whose body the stamp did not reach
//! answers [`ResultAlias::Unread`], which every reader here takes as naming
//! every argument it could.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ResultAlias;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, StorageOrigin};

use super::OwnershipFacts;

impl OwnershipFacts {
    /// Which argument of a call to `target` its result names.
    ///
    /// A call through a trait slot runs one of the slot's bodies, chosen at run
    /// time, so its answer is the join over all of them: a precise verdict only
    /// when every declarer agrees. A function value may be any function of
    /// the program. A constructor, a builtin and an extern run no body that
    /// could hand back a view of an argument: they allocate, compute, or return
    /// a raw address.
    pub fn result_alias(&self, target: &HirCallTarget) -> ResultAlias {
        if let Some(bodies) = self.slot_bodies(target) {
            let mut verdicts = bodies.into_iter().map(|body| self.stamped_alias(body));
            let Some(first) = verdicts.next() else {
                return ResultAlias::Unread;
            };
            return verdicts.fold(first, ResultAlias::join);
        }
        match target {
            HirCallTarget::Indirect(_) => return ResultAlias::AnyInput,
            HirCallTarget::Constructor(_)
            | HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Import(_) => return ResultAlias::NoInput,
            HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::TraitMethod { .. } => {}
        }
        match self.resolve(target) {
            Some(fid) => self.stamped_alias(fid),
            None => ResultAlias::Unread,
        }
    }

    /// The arguments of `call` whose storage its result, typed `result_ty`,
    /// may name: the one argument a precise verdict names, none for a result
    /// proven to name no argument, and every argument otherwise: a body read
    /// and not narrowed, and a body no stamp reached (a function synthesised
    /// after the stamp, a slot with no body). An argument holding no pointer is
    /// never one.
    ///
    /// The one argument a precise verdict names is followed down a chain of
    /// such calls (`whole_value`): `b.setEnv(k, v).setDirectory(d)`
    /// names `b`, not the inner call, so a binding of the chain joins `b`
    /// rather than reading as a second owner of it.
    ///
    /// The one answer the escape walk, the release side and the naming of
    /// owned argument temporaries read, so a result one of them follows back to
    /// an argument the others cannot read as unrelated. Listing too many costs
    /// a tier (an argument kept off the stack) or a leak (an argument withheld,
    /// a temporary left unnamed); listing too few frees one value twice.
    ///
    /// A `string` result is left to the string-ownership passes, which decide
    /// its copies, and a strong-refcounted one carries a count of its own.
    pub fn arguments_named_by_result<'e>(
        &self,
        call: &'e HirCallExpr,
        result_ty: &HirType,
    ) -> Vec<&'e HirExpr> {
        match self.names_an_object(result_ty) {
            true => self.arguments_behind_result(call),
            false => Vec::new(),
        }
    }

    /// The container `read` projects out of, when what it yields may name storage the
    /// container releases: the receiver of `object.field`, `object?.field` and
    /// `array[i]`. `None` for any other expression, and for a read whose value is only
    /// numbers ([`Self::names_no_storage`]).
    ///
    /// A value that leaves keeps this container alive: released with its frame, it
    /// would free what the value still names, such as the `state` a task reads after
    /// `job` in `spawn work(job.state)`. A copied number names nothing of it, so
    /// `return box.value` leaves `box` in the frame.
    ///
    /// A strong handle that pays its own count is not told apart here: the walks ask
    /// [`HirExpr::is_counted_projection`] of the value that leaves, and never of a
    /// receiver met on the way. In `return o.table.child` the child takes no count, so
    /// it is `o` that keeps the table.
    pub fn container_kept_by<'e>(&self, read: &'e HirExpr) -> Option<&'e HirExpr> {
        if self.names_no_storage(&read.ty) {
            return None;
        }
        match &read.kind {
            HirExprKind::Field(field) | HirExprKind::SafeField(field) => Some(&field.receiver),
            HirExprKind::Index(index) => Some(&index.receiver),
            _ => None,
        }
    }

    /// `true` when a value of type `ty` names storage one owner releases: an object,
    /// an array, or a struct or an enum holding one. A `string` and a counted handle
    /// answer `false`: other passes settle who releases them.
    pub fn names_an_object(&self, ty: &HirType) -> bool {
        let value = ty.peel_nullable();
        let decided_elsewhere = matches!(value, HirType::String) || value.is_strong_refcounted();
        value.can_carry_storage() && !self.names_no_storage(value) && !decided_elsewhere
    }

    /// The arguments whose text `value` may be, or may hold: what the pass that
    /// decides who frees a string asks of a call's result.
    ///
    /// A `string` result may be an argument itself, which
    /// [`Self::arguments_named_by_result`] leaves out. Any other result may
    /// carry one inside it: `wrap(text)` answering `Item { text: text }`.
    ///
    /// Empty for anything that is not a call.
    pub fn arguments_whose_text_is_in<'e>(&self, value: &'e HirExpr) -> Vec<&'e HirExpr> {
        let StorageOrigin::Call(call) = value.storage_origin() else {
            return Vec::new();
        };
        match value.ty.peel_nullable() == &HirType::String {
            true => self.arguments_behind_result(call),
            false => self.arguments_named_by_result(call, &value.ty),
        }
    }

    /// The arguments the callee's verdict leaves as possible owners of its
    /// result, those holding no pointer left out.
    fn arguments_behind_result<'e>(&self, call: &'e HirCallExpr) -> Vec<&'e HirExpr> {
        let named: Vec<&HirExpr> = match self.result_alias(&call.target) {
            ResultAlias::NoInput => Vec::new(),
            ResultAlias::Input { index } => match call.args.get(index) {
                Some(arg) => vec![self.whole_value(arg)],
                None => call.args.iter().collect(),
            },
            ResultAlias::AnyInput | ResultAlias::Unread => call.args.iter().collect(),
        };
        named
            .into_iter()
            .filter(|arg| !arg.ty.is_value_primitive())
            .collect()
    }

    /// `true` when `value` is the result of a call, awaited or not, that may name storage one of its
    /// arguments holds: a view the argument's owner keeps, which owes the
    /// caller no release.
    pub fn result_names_an_argument(&self, value: &HirExpr) -> bool {
        let StorageOrigin::Call(call) = value.storage_origin() else {
            return false;
        };
        !self.arguments_named_by_result(call, &value.ty).is_empty()
    }

    /// Whether `expr` awaits a task where it is launched and the result may name
    /// one of its arguments. The task cannot release what its awaiter still
    /// reads, so the frame names that argument and releases it, as for the same
    /// call written plainly; any other launch hands a fresh argument to its task.
    ///
    /// Asked at the awaited type: the launch's own is a `Future`, which names no
    /// storage.
    pub fn awaited_result_names_an_argument(&self, expr: &HirExpr) -> bool {
        let is_awaited = matches!(
            expr.kind,
            HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_)
        );
        let awaited = expr.produced_by_call().filter(|_| is_awaited);
        awaited.is_some_and(|result| {
            let named = self.arguments_named_by_result(result.call, result.read_at);
            !named.is_empty()
        })
    }

    /// The expression `value` is, whole: `value` itself, or — while it is a
    /// call whose result is exactly one of its arguments — that argument.
    ///
    /// Each step descends into a sub-expression, so the walk ends. A call
    /// whose result is anything less than one argument whole stops it: that
    /// call is what the value is.
    fn whole_value<'e>(&self, value: &'e HirExpr) -> &'e HirExpr {
        let mut current = value;
        while let HirExprKind::Call(call) = &current.peel_transparent().kind {
            let Some(index) = self.result_alias(&call.target).whole_input() else {
                break;
            };
            let Some(argument) = call.args.get(index) else {
                break;
            };
            current = argument;
        }
        current
    }

    fn stamped_alias(&self, function: FunctionId) -> ResultAlias {
        self.results
            .get(function.index())
            .copied()
            .unwrap_or(ResultAlias::Unread)
    }
}

#[cfg(test)]
mod reading_tests;
#[cfg(test)]
mod tests;
