//! Which parameters every caller hands a value that cannot be null: the
//! interprocedural half of [`super::local_nullability`].
//!
//! A `Shared<T>` parameter is `MaybeNull` by construction: a caller may pass an
//! element read out of a slot nothing wrote. When every call site passes a
//! value its own frame proves non-null (a fresh allocation, a proven local, a
//! proven parameter of its own), the parameter is `NonNull` and its refcount
//! operations drop their null test.
//!
//! Which slots are asked at all is [`AskedSlots`]'s.
//!
//! A caller's local is proven from its initialisers, which may read its own
//! parameters, and its parameters from *its* callers. So the proven set is the
//! greatest fixed point of one system over every parameter slot and every
//! provable local of the program, and a recursive call backs itself exactly as
//! far as the outermost call does.
//!
//! Each proof is a conjunction, so the system is solved by one propagation from
//! what is refuted ([`Requirements`]), on the reading each body gave once.
//!
//! A parameter wrongly `MaybeNull` costs a compare; one wrongly `NonNull` is a
//! refcount store through a null header.
//!
//! Entry: the program and each function's [`BodyReading`]. Exit:
//! [`ProvenParams`].

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_facts::call::param_index::{ParamIndex, ParamRows};
use axle_sema_facts::call::resolve::FunctionIndex;
use axle_sema_kernel::dataflow::conjunctive::Requirements;

use super::body_reading::{BodyReading, CallNeeds};
use super::param_slots::AskedSlots;
use super::value_needs::{Backing, Needs};

/// One flag per parameter: whether every call site proves it non-null.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ProvenParams {
    rows: ParamRows,
}

impl ProvenParams {
    /// The proof for `program`, from each function's reading in
    /// `program.functions` order.
    pub(super) fn of(program: &HirProgram, bodies: &[BodyReading]) -> Self {
        let mut system = ProgramSystem::over(program, bodies);
        system.refute_unasked(&AskedSlots::of(program, bodies));
        for (position, (f, body)) in program.functions.iter().zip(bodies).enumerate() {
            system.post_function(position, f, body);
        }
        system.proven()
    }

    /// The proven parameters of `f`, the function at `position`.
    pub(super) fn of_function(&self, position: usize, f: &HirFunction) -> HashSet<ParamId> {
        let flags = self.rows.get(position).map_or(&[][..], Vec::as_slice);
        f.params
            .iter()
            .zip(flags)
            .filter_map(|(param, proven)| proven.then_some(param.id))
            .collect()
    }
}

/// The program-wide system: a local needs what its values need, a slot needs
/// what each call site passes it.
///
/// The parameter slots are its first nodes, numbered by [`ParamIndex`]; each
/// function's provable locals follow, in `program.functions` order.
struct ProgramSystem {
    slots: ParamIndex,
    functions: FunctionIndex,
    requirements: Requirements,
    /// The node the next function's first local takes.
    next_local: usize,
}

impl ProgramSystem {
    fn over(program: &HirProgram, bodies: &[BodyReading]) -> Self {
        let slots = ParamIndex::new(program);
        let locals: usize = bodies.iter().map(|body| body.locals.len()).sum();
        ProgramSystem {
            requirements: Requirements::over(slots.len() + locals),
            next_local: slots.len(),
            functions: FunctionIndex::new(program),
            slots,
        }
    }

    fn refute_unasked(&mut self, asked: &AskedSlots) {
        for (position, flags) in asked.rows().iter().enumerate() {
            for (slot, asked) in self.slots.nodes_of(position).zip(flags) {
                if !asked {
                    self.requirements.refute(slot);
                }
            }
        }
    }

    /// Post what the locals of `f`, the function at `position`, need, and
    /// what each of its calls passes.
    fn post_function(&mut self, position: usize, f: &HirFunction, body: &BodyReading) {
        let frame = FrameNodes {
            locals: body
                .locals
                .iter()
                .zip(self.next_local..)
                .map(|((id, _), node)| (*id, node))
                .collect(),
            params: f
                .params
                .iter()
                .map(|param| param.id)
                .zip(self.slots.nodes_of(position))
                .collect(),
        };
        for ((_, needs), node) in body.locals.iter().zip(self.next_local..) {
            frame.post(needs, &mut self.requirements, node);
        }
        for call in &body.calls {
            self.post_call(&frame, call);
        }
        self.next_local += body.locals.len();
    }

    /// Every slot of the callee votes at every site: a site that passes no
    /// argument for it backs nothing. A callee this program does not hold has
    /// no slot to vote on.
    fn post_call(&mut self, caller: &FrameNodes, call: &CallNeeds) {
        let Some(callee) = self.functions.of(call.callee) else {
            return;
        };
        for (index, slot) in self.slots.nodes_of(callee).enumerate() {
            match call.args.get(index) {
                Some(needs) => caller.post(needs, &mut self.requirements, slot),
                None => self.requirements.refute(slot),
            }
        }
    }

    fn proven(self) -> ProvenParams {
        let holding = self.requirements.holding();
        ProvenParams {
            rows: self.slots.explode_labels(&holding),
        }
    }
}

/// Where one function's bindings sit in the program-wide system.
struct FrameNodes {
    locals: HashMap<LocalId, usize>,
    params: HashMap<ParamId, usize>,
}

impl FrameNodes {
    /// Post `needs`, read in this frame, on `node`.
    fn post(&self, needs: &Needs, requirements: &mut Requirements, node: usize) {
        let local = |id: LocalId| {
            let slot = self.locals.get(&id);
            slot.map_or(Backing::Unproven, |slot| Backing::Node(*slot))
        };
        let param = |id: ParamId| {
            let slot = self.params.get(&id);
            slot.map_or(Backing::Unproven, |slot| Backing::Node(*slot))
        };
        needs.post(requirements, node, local, param);
    }
}

#[cfg(test)]
#[path = "param_nullability_tests.rs"]
mod tests;
