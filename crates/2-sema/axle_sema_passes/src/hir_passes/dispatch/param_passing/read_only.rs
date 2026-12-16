//! The read-only half of [`super`]: which struct parameters a callee only reads,
//! so each call can hand them a pointer where the by-value form spreads the
//! aggregate over scalar arguments.
//!
//! Pipeline role: runs after the lending, so every write channel a body opens on
//! a parameter is already a `&place` the walk can see. Entry: parameters carrying
//! the signature stamp. Exit: a [`ParamPassing::ByReadOnlyAddress`] on exactly the
//! parameters that pass every gate below, and a journal line for each parameter
//! the pass looked at.
//!
//! The pointer addresses a copy the caller makes for the call, or the caller's own
//! incoming copy when `read_only_forwarding` stamps the argument as that parameter
//! (codegen's convention for this passing), so the callee reads the value the
//! argument had at the call and no write — the callee's, a callee's callee, or
//! another path to the original — can reach what it reads. That is why no alias
//! question is asked of the caller, and why the callee's `readonly` and `noalias`
//! claims hold.
//!
//! Two kinds of gate, both refusing toward the by-value shape:
//!
//! - **the function**: every caller must reach the body by a direct call that
//!   reads this stamp. A function value, a trait slot, a `spawn`, a constructor or
//!   a foreign caller knows a signature of types only, so such a body keeps the
//!   convention its contract states.
//! - **the parameter**: the body must neither write the struct nor take its
//!   address nor let a closure capture it ([`uses::Offences`]). Whole-value reads
//!   are free — they load the aggregate from the copy — and a field projection is
//!   a read.
//!
//! A struct narrow enough for the argument registers stays by value: a pointer
//! would trade register arguments for a store and a reload.

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_hir_core::ids::{FunctionId, ParamId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ParamPassing;

use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_sema_decisions::{record, recording, Blocker, Decision, Outcome, Subject};

use super::uses::{FunctionValues, Offence, Offences, SelfCalls};

#[cfg(test)]
#[path = "read_only_tests.rs"]
mod tests;

/// The schedule label a journal line is filed under.
const PASS_NAME: &str = "param_passing";

/// The number of scalar leaves from which a struct is passed behind a pointer: a
/// struct of this many scalars takes every integer argument register of the
/// common SysV targets (Win64 has fewer), so the by-value form would leave none
/// for the other arguments and spill the rest to the stack.
const LEND_MIN_SCALARS: usize = 6;

/// How many levels of nested struct are counted before the rest is left
/// uncounted. An uncounted struct contributes nothing, which keeps the by-value
/// convention: the pass refuses toward it, and lending a struct it could not
/// size would trade register arguments for a store it may not repay.
const NESTING_DEPTH_CAP: usize = 8;

/// Stamp [`ParamPassing::ByReadOnlyAddress`] on every parameter the gates admit.
pub(super) fn run(program: &mut HirProgram, launched: &HashSet<FunctionId>) {
    let lent = Judge::of(program, launched).lent_parameters();
    for f in &mut program.functions {
        let function = f.id;
        for p in &mut f.params {
            let key = ParamKey {
                function,
                param: p.id,
            };
            if lent.contains(&key) {
                p.set_passing(ParamPassing::ByReadOnlyAddress);
            }
        }
    }
}

/// A parameter, named by its function: parameter ids restart in every function.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ParamKey {
    function: FunctionId,
    param: ParamId,
}

/// The premise a parameter lacked, in the journal's vocabulary and in words.
#[derive(Clone, Copy)]
struct Refusal {
    blocker: Blocker,
    why: &'static str,
}

impl From<Offence> for Refusal {
    fn from(offence: Offence) -> Self {
        Refusal {
            blocker: offence.blocker(),
            why: offence.why(),
        }
    }
}

/// What the pass concluded for one parameter.
enum Verdict {
    Lend,
    Keep(Refusal),
}

/// The whole-program facts the function gates read, and the verdicts they feed.
struct Judge<'a> {
    program: &'a HirProgram,
    launched: &'a HashSet<FunctionId>,
    as_value: HashSet<FunctionId>,
    in_trait_slots: HashSet<FunctionId>,
}

impl<'a> Judge<'a> {
    fn of(program: &'a HirProgram, launched: &'a HashSet<FunctionId>) -> Self {
        Self {
            program,
            launched,
            as_value: FunctionValues::in_program(program),
            in_trait_slots: trait_slot_bodies(program),
        }
    }

    /// The parameters to hand over by a read-only address, journalled one by one.
    fn lent_parameters(&self) -> HashSet<ParamKey> {
        let mut lent = HashSet::new();
        for f in self
            .program
            .functions
            .iter()
            .filter(|f| !f.is_native && !f.is_template_body)
        {
            let candidates = self.candidates_of(f);
            if candidates.is_empty() {
                continue;
            }
            let barred = self.bar_on(f);
            let offences = match barred {
                Some(_) => HashMap::new(),
                None => Offences::scan(&f.body, candidates.iter().map(|p| p.id)),
            };
            for p in candidates {
                let verdict = self.verdict(p, barred, &offences);
                record_verdict(f, p, &verdict);
                if matches!(verdict, Verdict::Lend) {
                    lent.insert(ParamKey {
                        function: f.id,
                        param: p.id,
                    });
                }
            }
        }
        lent
    }

    /// The by-value, non-`mut` struct parameters of `f` other than its receiver:
    /// the only ones the gates are asked about.
    fn candidates_of<'f>(&self, f: &'f HirFunction) -> Vec<&'f HirParameter> {
        let receiver = f.receiver_param();
        f.params
            .iter()
            .filter(|p| {
                p.passing == ParamPassing::ByValue
                    && p.ownership != OwnershipKind::Mutable
                    && Some(p.id) != receiver
                    && self.is_struct(&p.ty)
            })
            .collect()
    }

    fn verdict(
        &self,
        p: &HirParameter,
        barred: Option<Refusal>,
        offences: &HashMap<ParamId, Offence>,
    ) -> Verdict {
        if p.ownership == OwnershipKind::Owned {
            return Verdict::Keep(Refusal {
                blocker: Blocker::ParameterOwnsItsArgument,
                why: "`own` hands the value over, so the callee is not reading a borrowed copy",
            });
        }

        if self.scalar_leaves(&p.ty, NESTING_DEPTH_CAP) < LEND_MIN_SCALARS {
            return Verdict::Keep(Refusal {
                blocker: Blocker::StructFitsInArgumentRegisters,
                why: "the struct is narrow enough to travel in argument registers",
            });
        }

        if let Some(refusal) = barred {
            return Verdict::Keep(refusal);
        }

        match offences.get(&p.id) {
            Some(offence) => Verdict::Keep(Refusal::from(*offence)),
            None => Verdict::Lend,
        }
    }

    /// Why no parameter of `f` may be lent, when that is a fact of the function.
    fn bar_on(&self, f: &HirFunction) -> Option<Refusal> {
        let shared = |why: &'static str| {
            Some(Refusal {
                blocker: Blocker::SignatureSharedWithIndirectCallers,
                why,
            })
        };
        if !f.admits_by_address_params() {
            return shared(
                "an `extern`, `async`, constructor, destructor or closure-environment function \
                 keeps the by-value convention",
            );
        }
        if !f.is_source_body() || f.carried_body {
            return Some(Refusal {
                blocker: Blocker::BodyNotAnalysable,
                why: "the body is not the source's: a precompiled generic's, or unreachable",
            });
        }

        if self.launched.contains(&f.id) {
            return shared("a `spawn` launches it on copies of its arguments");
        }

        if self.as_value.contains(&f.id) {
            return shared("it is used as a function value, whose callers know only the types");
        }

        if self.in_trait_slots.contains(&f.id) {
            return shared("a trait slot can select it, and the contract's callers pass by value");
        }

        if SelfCalls::found_in(self.program, f) {
            return Some(Refusal {
                blocker: Blocker::FunctionCallsItself,
                why: "its tail-call rewrite owns the by-value shape of every parameter",
            });
        }
        None
    }

    fn is_struct(&self, ty: &HirType) -> bool {
        self.struct_fields(ty).is_some()
    }

    /// The fields of `ty` when it is a struct, `None` for anything else.
    fn struct_fields(&self, ty: &HirType) -> Option<&[HirField]> {
        let HirType::User(id) = ty else {
            return None;
        };
        match self.program.try_type_def(*id) {
            Some(HirTypeDef::Struct { fields, .. }) => Some(fields),
            _ => None,
        }
    }

    /// How many scalars `ty` flattens to, looking `depth` struct levels down.
    /// A static array counts as wide: its elements are not enumerated, and
    /// spreading one over arguments is never the cheap shape.
    fn scalar_leaves(&self, ty: &HirType, depth: usize) -> usize {
        if ty.is_static_array() {
            return LEND_MIN_SCALARS;
        }
        let Some(fields) = self.struct_fields(ty) else {
            return 1;
        };
        let Some(inner_depth) = depth.checked_sub(1) else {
            return 0;
        };
        fields
            .iter()
            .map(|field| self.scalar_leaves(&field.ty, inner_depth))
            .fold(0, usize::saturating_add)
    }
}

/// Record one parameter's verdict, when a journal is recording.
fn record_verdict(f: &HirFunction, p: &HirParameter, verdict: &Verdict) {
    if !recording() {
        return;
    }
    let (outcome, why) = match verdict {
        Verdict::Lend => (
            Outcome::Applied(Reason::NoWriteThroughAndNoEscape),
            "passed as the address of storage the caller provides; the body only reads it",
        ),
        Verdict::Keep(refusal) => (Outcome::Declined(refusal.blocker), refusal.why),
    };
    let function = f.id;
    let detail = format!("`{}` parameter `{}`: {why}", f.name, p.name);
    record(move || Decision {
        pass: PASS_NAME,
        function: Some(function),
        node: None,
        subject: Subject::ParameterAbi,
        outcome,
        detail,
    });
}

/// The bodies a call through a trait can select: every method of a type that lists
/// a trait, those of its bases, every impl-block arm, and every default body a
/// class that omits the method has grafted.
fn trait_slot_bodies(program: &HirProgram) -> HashSet<FunctionId> {
    let mut bodies: HashSet<FunctionId> = program.impl_methods.iter().map(|m| m.function).collect();
    bodies.extend(program.trait_default_impls.iter().map(|row| row.function));
    for (id, def) in &program.types {
        if def.implemented_traits().is_empty() {
            continue;
        }
        for level in program.base_chain(*id) {
            if let Some(ancestor) = program.try_type_def(level) {
                bodies.extend(ancestor.method_slots().iter().copied());
            }
        }
    }
    bodies
}
