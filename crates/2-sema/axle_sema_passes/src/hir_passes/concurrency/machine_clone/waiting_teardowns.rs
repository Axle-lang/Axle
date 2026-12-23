//! Which functions may release an object whose destructor lets another task run.
//!
//! The teardowns are inserted after the clones are cut, so the frame form of a
//! body says nothing of the destructors its scope exits will run. This reads
//! them off the types instead: a function that names a type may release a value
//! of it, and releasing a value releases what it holds.
//!
//! One backward reach over functions and types, seeded by the destructors that
//! may let another task run. It climbs from a destructor to its class, from a
//! type to every type and function naming it, and from a function to its
//! callers on the same frame.
//!
//! # Which way "conservative" runs
//!
//! Every edge over-approximates: a function named here keeps its stack, which
//! costs memory. A missed one would park under a resume.
//!
//! Entry: the built HIR and its suspension fact. Exit: the answer per
//! function; the program is unchanged.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, TypeId};

use axle_hir::program::HirProgram;

use axle_sema_facts::call::from_hir::{self, EdgeSemantics, TraitPolicy};
use axle_sema_facts::call::suspending::SuspendingFrames;
use axle_sema_kernel::dataflow;
use axle_sema_kernel::graph::cfg::CfgError;

use crate::hir_passes::reach::{BodyReferences, TypeEdges};

/// The functions whose frame may run a destructor that lets another task run.
#[derive(Debug, Default)]
pub(super) struct WaitingTeardowns {
    functions: HashSet<FunctionId>,
}

impl WaitingTeardowns {
    /// The answer for `program`, empty when none of its destructors waits.
    pub(super) fn of(
        program: &HirProgram,
        frames: &SuspendingFrames,
        traits: TraitPolicy<'_>,
    ) -> Result<Self, CfgError> {
        let waiting: Vec<FunctionId> = program
            .functions
            .iter()
            .filter(|f| f.kind.destructor_class().is_some())
            .map(|f| f.id)
            .filter(|&destructor| frames.lets_another_task_run(program, destructor))
            .collect();
        if waiting.is_empty() {
            return Ok(Self::default());
        }
        let releasers = Releasers::of(program, traits)?;
        Ok(Self {
            functions: releasers.reaching(waiting),
        })
    }

    /// Whether `function`'s frame may run one of those destructors.
    pub(super) fn may_run_in(&self, function: FunctionId) -> bool {
        self.functions.contains(&function)
    }
}

/// Who may run a release, one step up: the edges the reach climbs.
struct Releasers {
    /// Functions first, by id; type `t` is node `functions + t`.
    functions: u32,
    above: HashMap<u32, Vec<u32>>,
}

impl Releasers {
    fn of(program: &HirProgram, traits: TraitPolicy<'_>) -> Result<Self, CfgError> {
        let calls = from_hir::build(program, EdgeSemantics::CallerFrameOnly, traits)?;
        let types = TypeEdges::of(program);
        let mut releasers = Self {
            functions: program.functions.len() as u32,
            above: HashMap::new(),
        };
        for (ty, _) in &program.types {
            let holder = releasers.type_node(*ty);
            for &held in types.types_of(*ty) {
                let held = releasers.type_node(held);
                releasers.climb(held, holder);
            }
        }
        for f in &program.functions {
            for ty in BodyReferences::of(f).types {
                let named = releasers.type_node(ty);
                releasers.climb(named, f.id.0);
            }
            if let Some(class) = f.kind.destructor_class() {
                let class = releasers.type_node(class);
                releasers.climb(f.id.0, class);
            }
        }
        for (callee, callers) in calls.graph.preds().iter().enumerate() {
            for &caller in callers {
                releasers.climb(callee as u32, caller as u32);
            }
        }
        Ok(releasers)
    }

    fn type_node(&self, ty: TypeId) -> u32 {
        self.functions + ty.0
    }

    fn climb(&mut self, from: u32, to: u32) {
        self.above.entry(from).or_default().push(to);
    }

    /// The functions a reach seeded by `destructors` climbs to.
    fn reaching(&self, destructors: Vec<FunctionId>) -> HashSet<FunctionId> {
        let seeds = destructors.into_iter().map(|f| f.0);
        dataflow::propagate(seeds, |node| {
            self.above.get(&node).into_iter().flatten().copied()
        })
        .into_iter()
        .filter(|&node| node < self.functions)
        .map(FunctionId::new)
        .collect()
    }
}
