//! Who keeps an argument past the call that takes it — the one question every
//! placement bounded by a frame, an iteration or a scope asks of a call.
//!
//! Entry: a call target and an argument position. Exit: an
//! [`ArgumentHolders`], the set of parties that may still hold the value once
//! the call returns. [`OwnershipFacts::retains_arg`],
//! [`OwnershipFacts::retains_arg_or_frames_it`], [`OwnershipFacts::moves_into_container`],
//! [`OwnershipFacts::lends_arg`] and [`OwnershipFacts::lends_address`] are
//! projections of it, so no reader can ask a narrower question than the one a
//! sibling answers.
//!
//! A call through a trait slot names no body, so the answer is the **join** over
//! every body the slot can run, on all three axes at once. Joining one axis and
//! reading the others off the target alone is how a machine or container-moving
//! declarer went unseen.
//!
//! # Which way it errs
//!
//! Towards **kept**: an unresolved callee, an index past the table and a slot
//! whose declarer set is not known whole all answer "the callee keeps it",
//! which costs a heap tier or a leak and never a freed-while-held value.

use axle_hir_core::tables::builtins::builtin_retains_arg;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ContainerMove, ResultAlias};

use axle_hir::expr::HirCallTarget;
use axle_hir::program::{HirProgram, ObjectAddress};

use super::OwnershipFacts;

/// The parties that may still hold an argument after the call returns.
///
/// Each axis is a distinct reason a placement must not trust the call: the
/// callee's own body or signature, the coroutine frame a machine callee moves
/// its arguments into, and the owned container a move-in slot stores into.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[must_use]
pub struct ArgumentHolders {
    /// The callee's parameter is `own`, or its body parks it past the call, or
    /// the callee is not resolved.
    pub callee: bool,
    /// The callee is a machine: its arguments live in the frame the caller's
    /// `Future` owns.
    pub coroutine_frame: bool,
    /// The parameter is a move-in slot of an owned container.
    pub container: bool,
}

impl ArgumentHolders {
    /// Nobody holds the argument: the call only reads it.
    pub const NONE: Self = Self {
        callee: false,
        coroutine_frame: false,
        container: false,
    };

    /// The callee holds it: what an unresolved target answers.
    const CALLEE: Self = Self {
        callee: true,
        ..Self::NONE
    };

    /// Everyone either side names.
    pub fn join(self, other: Self) -> Self {
        Self {
            callee: self.callee || other.callee,
            coroutine_frame: self.coroutine_frame || other.coroutine_frame,
            container: self.container || other.container,
        }
    }

    /// Some party holds the argument.
    pub fn any(self) -> bool {
        self != Self::NONE
    }
}

/// Whether the declarers a trait slot can reach are all the ones the value
/// will ever meet.
///
/// A stdlib build compiles the library alone: a class a user writes later can
/// declare a stdlib trait and run behind a call whose placement was decided,
/// and persisted, without it. A user build holds the whole program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImplementerSet {
    /// Every declarer of every trait is in this program.
    Closed,
    /// A later program may add declarers this one cannot see.
    Open,
}

impl ImplementerSet {
    /// The set `program` is compiled against.
    pub(super) fn of(program: &HirProgram) -> Self {
        match program.is_stdlib_build {
            true => Self::Open,
            false => Self::Closed,
        }
    }
}

impl OwnershipFacts {
    /// The parties that may hold argument `i` of a call to `target` once it
    /// returns; joined over the bodies of a trait slot.
    ///
    /// The one door for "does this call keep argument `i`"; the questions
    /// below read a subset of it, and a reader picks the one whose subset is
    /// the question:
    ///
    /// | question | answer |
    /// |---|---|
    /// | [`Self::retains_arg`] | the callee only |
    /// | [`Self::retains_arg_or_frames_it`] | the callee or a coroutine frame |
    /// | [`Self::moves_into_container`] | an owned container only |
    /// | [`Self::lends_arg`], [`Self::lends_address`] | nobody (`any()` false), plus a condition on the value |
    /// | `.any()` | every party: the widest keep |
    ///
    /// Reading a narrower subset than the question needs is the unsafe
    /// direction (a release of storage somebody holds); widening toward
    /// `.any()` only costs a leak.
    pub fn holders_of(&self, target: &HirCallTarget, i: usize) -> ArgumentHolders {
        match self.slot_bodies(target) {
            Some(bodies) => bodies
                .into_iter()
                .map(|body| self.holders_of_named(&HirCallTarget::Function(body), i))
                .fold(ArgumentHolders::NONE, ArgumentHolders::join),
            None => self.holders_of_named(target, i),
        }
    }

    /// [`Self::holders_of`] for a target that is one body, a builtin or
    /// unresolved.
    fn holders_of_named(&self, target: &HirCallTarget, i: usize) -> ArgumentHolders {
        // A builtin's row declares whether it keeps an argument.
        if let HirCallTarget::Builtin(id) = target {
            return ArgumentHolders {
                callee: builtin_retains_arg(*id),
                ..ArgumentHolders::NONE
            };
        }
        // A lane operation reads or writes the elements an address names and
        // yields lanes or a scalar: no body runs, so nothing is parked and the
        // result cannot be a view. Left to the unresolved default, the
        // `autovec` loads of a buffer would read as a keeper of it.
        if matches!(target, HirCallTarget::VectorBuiltin { .. }) {
            return ArgumentHolders::NONE;
        }
        let Some(fid) = self.resolve(target) else {
            return ArgumentHolders::CALLEE;
        };
        let index = fid.index();
        ArgumentHolders {
            callee: self.parameter_outlives_call(index, i),
            coroutine_frame: self
                .machine_forms
                .get(index)
                .is_none_or(|form| form.is_machine()),
            container: matches!(
                self.container_move.get(index).and_then(|p| p.get(i)),
                Some(ContainerMove::Consumes)
            ),
        }
    }

    /// Whether parameter `i` of function `index` outlives the call: its body
    /// parks it (the `store_away` table, read first, since the convention
    /// answers `false` there, the double-free direction) or it is declared
    /// `own`. A parameter the tables do not reach is kept.
    fn parameter_outlives_call(&self, index: usize, i: usize) -> bool {
        let parked = self
            .store_away
            .get(index)
            .and_then(|p| p.get(i))
            .is_some_and(|keep| keep.retains());
        parked
            || match self.param_ownership.get(index).and_then(|p| p.get(i)) {
                Some(ownership) => ownership.retains_argument(),
                None => true,
            }
    }

    /// Whether the resolved callee keeps argument `i` past return: its
    /// parameter is `own` ([`axle_common::OwnershipKind::retains_argument`])
    /// **or** its body parks it.
    ///
    /// An unresolved callee or out-of-range index is `true`; a trait method
    /// retains when any body its slot can run does. Read by escape and
    /// `drop_insertion`; the owned-string pass adds a refusal for trait slots.
    pub fn retains_arg(&self, target: &HirCallTarget, i: usize) -> bool {
        self.holders_of(target, i).callee
    }

    /// The escape-pass variant of [`Self::retains_arg`]: a machine callee
    /// retains EVERY argument (moved into a heap coroutine frame the caller's
    /// `Future` owns). It can only widen the heap-resident set.
    pub fn retains_arg_or_frames_it(&self, target: &HirCallTarget, i: usize) -> bool {
        let holders = self.holders_of(target, i);
        holders.callee || holders.coroutine_frame
    }

    /// Whether argument `i` is **moved into an owned container slot**
    /// (`container_move == Consumes`) by the callee, or by any declarer of a
    /// trait slot: it lives on in the container, so a `HeapAlloc` passed there
    /// stays heap-resident. An unresolved callee is `false`, its escape already
    /// covered by `retains_arg`'s unknown default.
    pub fn moves_into_container(&self, target: &HirCallTarget, i: usize) -> bool {
        self.holders_of(target, i).container
    }

    /// Whether argument `i` of a call to `target`, whose value is typed
    /// `result`, is only **lent** for the length of the call — the question a
    /// placement bounded by its frame or its loop iteration asks of every call
    /// its value is passed to.
    ///
    /// Three halves. Nobody holds it ([`Self::holders_of`]). The call's value
    /// cannot name it ([`Self::result_cannot_name_an_argument`]). And the callee
    /// is one this program knows whole: a trait slot of a stdlib build can later
    /// run a body nobody here has read, and the placement it licenses is
    /// persisted with the library ([`ImplementerSet::Open`]).
    ///
    /// Which way it errs: a wrong `true` places the argument in a frame or an
    /// arena that is reclaimed while the value the call returned still points
    /// into it, a use-after-free; a wrong `false` keeps the argument on the heap
    /// and costs an allocator round trip per call.
    pub fn lends_arg(&self, target: &HirCallTarget, i: usize, result: &HirType) -> bool {
        self.result_cannot_name_an_argument(target, result) && self.nobody_keeps(target, i)
    }

    /// Whether the value a call to `target` yields, typed `result`, is certain
    /// not to be a view of one of its arguments.
    ///
    /// Two proofs answer it. The type: a number, `void` or a struct
    /// of plain data names no storage ([`Self::names_no_storage`]).
    /// And the callee's result alias ([`Self::result_alias`], the verdict the
    /// release side reads): a `string` result of a body whose verdict is
    /// [`ResultAlias::NoInput`] is a copy that names no argument, which is
    /// what lets a scratch buffer handed to `bytesToString` stay in its frame.
    ///
    /// The alias half is **limited to `string`**, and to a callee that is a body:
    /// a builtin, a constructor and an extern answer `NoInput` for what they
    /// compute, not for what a view of their operands could be. An object or an
    /// array result stays refused because it can embed the argument in a way only
    /// the callee's retention states, and that is what [`Self::nobody_keeps`] asks
    /// of the parameter, not of the result.
    pub(super) fn result_cannot_name_an_argument(
        &self,
        target: &HirCallTarget,
        result: &HirType,
    ) -> bool {
        if self.names_no_storage(result) || matches!(target, HirCallTarget::VectorBuiltin { .. }) {
            return true;
        }
        let is_a_string = matches!(result.peel_nullable(), HirType::String);
        let runs_a_body =
            self.resolve(target).is_some() || matches!(target, HirCallTarget::TraitMethod { .. });
        is_a_string && runs_a_body && self.result_alias(target) == ResultAlias::NoInput
    }

    /// Whether argument `i` of a call to `target` is lent as an **address**:
    /// nobody keeps it once the call returns, and `result`, what
    /// [`HirProgram::object_address_in`](axle_hir::program::HirProgram::object_address_in)
    /// answers for the call's type, cannot carry it back. The question a
    /// constructor asks of a call it hands its receiver to: can the object's
    /// address leave through it.
    ///
    /// It asks less of the value than [`Self::lends_arg`]: a `string` a getter
    /// returns may be the buffer a field of the argument owns, which is
    /// storage, and is never the argument's address. The holders half is the
    /// same, so a callee that stores its argument, or a slot that can run such
    /// a body, still keeps it.
    ///
    /// Which way it errs: a wrong `true` lets the object be released, or held
    /// in a frame slot, while the callee or the call's value still points into
    /// it; a wrong `false` keeps it with no holder left to release it.
    pub fn lends_address(&self, target: &HirCallTarget, i: usize, result: ObjectAddress) -> bool {
        // A lane builtin runs no body, so what it reads and yields is never an
        // address of the object; the disjunct holds that answer even if the
        // call's value type is a vector the type walk cannot resolve.
        (result == ObjectAddress::Absent || matches!(target, HirCallTarget::VectorBuiltin { .. }))
            && self.nobody_keeps(target, i)
    }

    /// The holders half both loans share: no party holds argument `i`, and
    /// the callee is one this program knows whole.
    fn nobody_keeps(&self, target: &HirCallTarget, i: usize) -> bool {
        !self.is_open_trait_slot(target) && !self.holders_of(target, i).any()
    }

    /// A trait slot whose declarers this program does not hold whole.
    pub(super) fn is_open_trait_slot(&self, target: &HirCallTarget) -> bool {
        self.declarers == ImplementerSet::Open
            && matches!(target, HirCallTarget::TraitMethod { .. })
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, TypeId};
    use axle_hir_core::positions::TraitMethodIndex;
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};
    use axle_hir_core::verdict::MachineForm;

    use axle_hir::program::HirProgram;

    use super::*;
    use crate::test_support::analyze_code;

    /// A trait with one reading declarer and one plain function that keeps
    /// its argument, so each axis can be raised on a known body.
    const SLOT: &str = "class Box { pub v : i32; Box(v : i32) { self.v = v; } }
trait Tap { fn tap(self, b : Box) : i32; }
class Quiet : Tap {
    n : i32;
    Quiet() { self.n = 0; }
    fn tap(self, b : Box) : i32 { return b.v; }
}
fn read(b : Box) : i32 { return b.v; }
fn take(own b : Box) : i32 { return b.v; }
fn main() : i32 { return 0; }
";

    fn function_index(program: &HirProgram, suffix: &str) -> usize {
        program
            .functions
            .iter()
            .position(|f| f.name.ends_with(suffix))
            .unwrap_or_else(|| panic!("the fixture declares no `{suffix}`"))
    }

    fn function_target(program: &HirProgram, suffix: &str) -> HirCallTarget {
        let index = u32::try_from(function_index(program, suffix)).expect("a small table");
        HirCallTarget::Function(FunctionId::new(index))
    }

    fn tap_slot(program: &HirProgram) -> HirCallTarget {
        let trait_id = program
            .types
            .iter()
            .find(|(_, def)| def.name() == "Tap")
            .map(|(id, _)| *id)
            .expect("the fixture declares `Tap`");
        HirCallTarget::TraitMethod {
            trait_id,
            method_index: TraitMethodIndex::new(0),
        }
    }

    fn facts_of(source: &str) -> (HirProgram, OwnershipFacts) {
        let program = analyze_code(source).expect("the slot fixture compiles");
        let facts = OwnershipFacts::build(&program);
        (program, facts)
    }

    #[test]
    fn test_holders_of_a_reading_callee_is_nobody() {
        let (program, facts) = facts_of(SLOT);
        let read = function_target(&program, "read");
        assert_eq!(facts.holders_of(&read, 0), ArgumentHolders::NONE);
        assert!(!facts.holders_of(&read, 0).any());
    }

    #[test]
    fn test_holders_of_an_own_parameter_is_the_callee() {
        let (program, facts) = facts_of(SLOT);
        let holders = facts.holders_of(&function_target(&program, "take"), 0);
        assert!(holders.callee && !holders.coroutine_frame && !holders.container);
    }

    #[test]
    fn test_holders_of_an_unresolved_callee_is_the_callee() {
        let (_, facts) = facts_of(SLOT);
        let unknown = HirCallTarget::Function(FunctionId::new(u32::MAX));
        assert!(facts.holders_of(&unknown, 0).callee);
        assert!(facts.retains_arg(&unknown, 0));
    }

    #[test]
    fn test_holders_of_a_slot_with_only_reading_declarers_is_nobody() {
        let (program, facts) = facts_of(SLOT);
        assert!(facts.slot_bodies(&tap_slot(&program)).is_some());
        assert_eq!(
            facts.holders_of(&tap_slot(&program), 0),
            ArgumentHolders::NONE
        );
    }

    /// One declarer that is a machine moves its arguments into a coroutine
    /// frame, whichever body the slot runs.
    #[test]
    fn test_retains_arg_or_frames_it_joins_a_slot_over_a_machine_declarer() {
        let (program, mut facts) = facts_of(SLOT);
        let body = function_index(&program, "tap");
        facts.machine_forms[body] = MachineForm::Unlowered;
        let slot = tap_slot(&program);
        assert!(facts.retains_arg_or_frames_it(&slot, 0));
        assert!(
            !facts.retains_arg(&slot, 0),
            "the callee itself keeps nothing"
        );
        assert!(!facts.lends_arg(&slot, 0, &HirType::I32));
    }

    /// One declarer that moves the argument into a container slot keeps it
    /// alive in that container.
    #[test]
    fn test_moves_into_container_joins_a_slot_over_a_consuming_declarer() {
        let (program, mut facts) = facts_of(SLOT);
        let body = function_index(&program, "tap");
        facts.container_move[body][1] = ContainerMove::Consumes;
        let slot = tap_slot(&program);
        assert!(facts.moves_into_container(&slot, 1));
        assert!(!facts.lends_arg(&slot, 1, &HirType::I32));
        assert!(facts.consumes_arg(&slot, 1));
    }

    /// The controls: the same slot with every declarer reading lends, in a
    /// build that holds the whole program.
    #[test]
    fn test_lends_arg_a_slot_with_only_reading_declarers_lends_in_a_closed_build() {
        let (program, facts) = facts_of(SLOT);
        assert!(facts.lends_arg(&tap_slot(&program), 1, &HirType::I32));
    }

    /// A stdlib build does not hold every declarer: a class a user writes
    /// later can run behind the slot, and the placement the loan licenses is
    /// persisted with the library.
    #[test]
    fn test_lends_arg_refuses_a_trait_slot_of_a_stdlib_build() {
        let mut program = analyze_code(SLOT).expect("the slot fixture compiles");
        program.is_stdlib_build = true;
        let facts = OwnershipFacts::build(&program);
        assert!(!facts.lends_arg(&tap_slot(&program), 1, &HirType::I32));
    }

    /// The refusal is the slot's alone: a named callee of a stdlib build is one
    /// body, read whole.
    #[test]
    fn test_lends_arg_a_named_callee_of_a_stdlib_build_still_lends() {
        let mut program = analyze_code(SLOT).expect("the slot fixture compiles");
        program.is_stdlib_build = true;
        let facts = OwnershipFacts::build(&program);
        assert!(facts.lends_arg(&function_target(&program, "read"), 0, &HirType::I32));
    }

    #[test]
    fn test_lends_arg_a_value_naming_storage_is_not_lent() {
        let (program, facts) = facts_of(SLOT);
        let object = HirType::User(TypeId::new(0));
        assert!(!facts.lends_arg(&function_target(&program, "read"), 0, &object));
    }

    /// A reading callee whose value carries no object address lends the
    /// argument's address; the same callee with a value that may carry one
    /// does not, and neither does a callee that keeps the argument.
    #[test]
    fn test_lends_address_needs_nobody_keeping_and_no_address_in_the_value() {
        let (program, facts) = facts_of(SLOT);
        let read = function_target(&program, "read");
        let take = function_target(&program, "take");
        assert!(facts.lends_address(&read, 0, ObjectAddress::Absent));
        assert!(!facts.lends_address(&read, 0, ObjectAddress::Possible));
        assert!(!facts.lends_address(&take, 0, ObjectAddress::Absent));
    }

    /// The loan asks the trait-slot question `lends_arg` asks: a stdlib build
    /// does not hold every declarer.
    #[test]
    fn test_lends_address_refuses_a_trait_slot_of_a_stdlib_build() {
        let mut program = analyze_code(SLOT).expect("the slot fixture compiles");
        program.is_stdlib_build = true;
        let facts = OwnershipFacts::build(&program);
        assert!(!facts.lends_address(&tap_slot(&program), 1, ObjectAddress::Absent));
    }

    /// A lane load reads the elements behind the buffer and yields lanes: it
    /// parks nothing, so the loop an `autovec` rewrite made of a scalar
    /// reduction lends the buffer exactly as the scalar loop did.
    #[test]
    fn test_lends_arg_a_vector_builtin_lends_the_buffer_it_loads_from() {
        let (_, facts) = facts_of(SLOT);
        let load = HirCallTarget::VectorBuiltin {
            shape: VectorShape {
                elem: VectorElem::I64,
                lanes: 2,
            },
            op: VectorOp::Load,
        };
        let lanes = HirType::Vec {
            elem: Box::new(HirType::I64),
            lanes: 2,
        };
        assert!(facts.lends_arg(&load, 0, &lanes));
        assert!(!facts.retains_arg(&load, 0));
    }

    /// A native that copies into a fresh string, a function returning a field of
    /// its argument, and a caller of both so neither body is unreached.
    const STRING_RESULTS: &str = "use std::text::bytesToString;
class Holder { pub name : string; Holder(name : string) { self.name = name; } }
fn name_of(h : Holder) : string { return h.name; }
fn scratch(n : i64) : string { var raw : i8[] = new i8[n]; return bytesToString(raw, n); }
fn main() : i32 {
    let h : Holder = new Holder(\"a\");
    let s : string = scratch(3);
    let t : string = name_of(h);
    return s.length + t.length;
}
";

    /// `bytesToString` is a native whose result the stdlib contract makes fresh,
    /// so its alias is `NoInput` and the buffer it reads is lent, not kept.
    #[test]
    fn test_lends_arg_a_string_copied_by_a_native_names_no_argument() {
        let program = analyze_code(STRING_RESULTS).expect("the fixture compiles");
        let index = function_index(&program, "bytesToString");
        assert_eq!(program.functions[index].result_alias, ResultAlias::NoInput);
        let facts = OwnershipFacts::build(&program);
        let target = function_target(&program, "bytesToString");
        assert!(facts.lends_arg(&target, 0, &HirType::String));
    }

    /// The control: the same callee, read as a native the stdlib declares as
    /// handing back a field of an argument, may return a view of the buffer.
    #[test]
    fn test_lends_arg_a_string_of_a_callee_that_may_name_an_argument_is_not_lent() {
        let mut program = analyze_code(STRING_RESULTS).expect("the fixture compiles");
        let index = function_index(&program, "bytesToString");
        for alias in [ResultAlias::AnyInput, ResultAlias::Input { index: 0 }] {
            program.functions[index].set_result_alias(alias);
            let facts = OwnershipFacts::build(&program);
            let target = function_target(&program, "bytesToString");
            assert!(!facts.lends_arg(&target, 0, &HirType::String), "{alias:?}");
        }
    }

    /// A getter's `string` is the buffer a field of its argument owns.
    #[test]
    fn test_lends_arg_a_getter_returning_a_field_string_is_not_lent() {
        let program = analyze_code(STRING_RESULTS).expect("the fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let getter = function_target(&program, "name_of");
        assert!(!facts.lends_arg(&getter, 0, &HirType::String));
    }

    /// The alias half answers for a `string` and for nothing that can embed the
    /// argument: an owned object result stays refused whatever the alias says.
    #[test]
    fn test_lends_arg_the_alias_proof_is_limited_to_a_string_result() {
        let program = analyze_code(STRING_RESULTS).expect("the fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let target = function_target(&program, "bytesToString");
        let object = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(0))));
        assert!(!facts.lends_arg(&target, 0, &object));
    }

    #[test]
    fn test_join_unites_every_axis() {
        let frame = ArgumentHolders {
            coroutine_frame: true,
            ..ArgumentHolders::NONE
        };
        let joined = ArgumentHolders::CALLEE.join(frame);
        assert!(joined.callee && joined.coroutine_frame && !joined.container);
        assert_eq!(
            ArgumentHolders::NONE.join(ArgumentHolders::NONE),
            ArgumentHolders::NONE
        );
    }
}
