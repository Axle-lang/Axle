//! What each constructor does with the object it builds — the one proof of
//! "this constructor keeps no copy of its receiver".
//!
//! Two readers rest on it and must answer alike, or one frees what the other
//! left standing:
//!
//! - the escape analysis, which keeps an allocation off the stack when its
//!   constructor parks the receiver somewhere that survives the frame (a field
//!   of an argument, a global, a collection): a stack slot is not memory any
//!   holder may release;
//! - the allocation lowering, which frees the block a raising constructor
//!   abandoned only when no copy of it can remain (`HirProgram::self_contained_ctors`,
//!   stamped from the members of this set).
//!
//! The question is "does a copy of `self` leave the constructor", which
//! [`super::capture`] already answers for the `nocapture` stamp: a field, an
//! element, a global, a closure, a launch, a returned or thrown value, or any
//! call argument it cannot clear counts as a copy. This walk relaxes exactly one
//! position, `super(…)`, because a constructor chain is the shape every
//! exception class has and `nocapture` must keep refusing it (the base
//! constructor writes through the receiver).
//!
//! `super(…)` is cleared only when the base constructor the node names is itself
//! in the set, so the verdict is a greatest fixpoint over the base chain: start
//! from every constructor with a body, and drop one whenever its walk finds the
//! receiver kept, until nothing moves.
//!
//! A constructor the walk cannot read — native, body-less, `async` — has no
//! verdict of its own ([`ReceiverFate::Unread`]): the release reader refuses it
//! (absence costs a leak on the throwing path), the escape reader leaves it
//! where it was, since a native constructor builds a handle the runtime owns.
//! Membership that was wrong would cost a use-after-free, so every unmodelled
//! position in a readable body excludes.
//!
//! Entry: the program. Exit: one [`ReceiverFate`] per constructor.

use std::collections::HashSet;

use axle_hir::{FunctionId, HirFunction, HirProgram, HirSuperCall};

use super::capture::{captured_params_policy, CapturePolicy};

/// What a constructor does with its receiver, as far as the body shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiverFate {
    /// No copy of the receiver leaves the constructor.
    Contained,
    /// A copy of the receiver leaves the constructor: parked in a field, an
    /// element, a global, a closure or a launch, returned, thrown, or handed to
    /// a call or a base constructor that may keep it.
    Parked,
    /// The body is not one this walk reads, or the function is no constructor.
    Unread,
}

/// The fate of every constructor of a program.
#[derive(Debug, Default, Clone)]
pub struct SelfContainedConstructors {
    contained: HashSet<FunctionId>,
    parked: HashSet<FunctionId>,
}

impl SelfContainedConstructors {
    /// The greatest set of constructors none of which keeps its receiver, a
    /// `super(…)` into a member counting as keeping nothing.
    pub fn of(program: &HirProgram) -> Self {
        let mut contained: HashSet<FunctionId> = program
            .functions
            .iter()
            .filter(|f| is_analysable_constructor(f))
            .map(|f| f.id)
            .collect();
        let mut parked = HashSet::new();
        loop {
            let keeping: Vec<FunctionId> = contained
                .iter()
                .copied()
                .filter(|id| {
                    program
                        .functions
                        .get(id.0 as usize)
                        .is_none_or(|f| keeps_receiver(f, &contained))
                })
                .collect();
            if keeping.is_empty() {
                return Self { contained, parked };
            }
            for id in keeping {
                contained.remove(&id);
                parked.insert(id);
            }
        }
    }

    /// What constructor `id` does with its receiver.
    pub fn fate_of(&self, id: FunctionId) -> ReceiverFate {
        match (self.contained.contains(&id), self.parked.contains(&id)) {
            (true, _) => ReceiverFate::Contained,
            (false, true) => ReceiverFate::Parked,
            (false, false) => ReceiverFate::Unread,
        }
    }

    /// The constructors proven to keep no copy, for the stamp that publishes
    /// them.
    pub fn into_contained(self) -> HashSet<FunctionId> {
        self.contained
    }
}

/// A constructor with a body this walk can read: a native one runs code the HIR
/// does not show, and an `async` body is a state machine whose receiver is a
/// frame field.
fn is_analysable_constructor(f: &HirFunction) -> bool {
    f.is_constructor() && f.holds_a_body() && !f.is_async && f.async_frame.is_none()
}

/// Whether a copy of `f`'s receiver leaves its body, taking a `super(…)` into a
/// constructor of `contained` as handing the receiver to something that keeps
/// nothing.
fn keeps_receiver(f: &HirFunction, contained: &HashSet<FunctionId>) -> bool {
    let Some(receiver) = f.receiver_param() else {
        return true;
    };
    let base_keeps_nothing =
        |call: &HirSuperCall| call.base_ctor.is_some_and(|base| contained.contains(&base));
    let policy = CapturePolicy {
        super_call_is_read_through: &base_keeps_nothing,
        ..CapturePolicy::default()
    };
    captured_params_policy(&f.body, Some(receiver.0), policy).contains(&receiver.0)
}
