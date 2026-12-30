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
            .filter(|&destructor| frames.lets_another_task_run(destructor))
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

/// A function or a type, as the reach climbs through both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Node {
    Function(FunctionId),
    Type(TypeId),
}

/// Who may run a release, one step up: the edges the reach climbs.
#[derive(Default)]
struct Releasers {
    above: HashMap<Node, Vec<Node>>,
}

impl Releasers {
    fn of(program: &HirProgram, traits: TraitPolicy<'_>) -> Result<Self, CfgError> {
        let calls = from_hir::build(program, EdgeSemantics::CallerFrameOnly, traits)?;
        let types = TypeEdges::of(program);
        let mut releasers = Self::default();
        for (holder, _) in &program.types {
            for &held in types.types_of(*holder) {
                releasers.climb(Node::Type(held), Node::Type(*holder));
            }
        }
        for f in &program.functions {
            for named in BodyReferences::of(f).types {
                releasers.climb(Node::Type(named), Node::Function(f.id));
            }
            if let Some(class) = f.kind.destructor_class() {
                releasers.climb(Node::Function(f.id), Node::Type(class));
            }
        }
        for (callee, callers) in calls.graph.preds().iter().enumerate() {
            for &caller in callers {
                releasers.climb(Self::called(callee), Self::called(caller));
            }
        }
        Ok(releasers)
    }

    /// The function at `position` of the call graph, which numbers them by id.
    fn called(position: usize) -> Node {
        Node::Function(FunctionId::new(position as u32))
    }

    fn climb(&mut self, from: Node, to: Node) {
        self.above.entry(from).or_default().push(to);
    }

    /// The functions a reach seeded by `destructors` climbs to.
    fn reaching(&self, destructors: Vec<FunctionId>) -> HashSet<FunctionId> {
        let seeds = destructors.into_iter().map(Node::Function);
        let reached = dataflow::propagate(seeds, |node| {
            self.above.get(&node).into_iter().flatten().copied()
        });
        reached
            .into_iter()
            .filter_map(|node| match node {
                Node::Function(function) => Some(function),
                Node::Type(_) => None,
            })
            .collect()
    }
}
