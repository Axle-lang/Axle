//! What the passes downstream read off a solved unit — and so which bodies are
//! worth solving at all.
//!
//! A solve is the expensive half of the relational pass, and it proves only what
//! somebody asks. Deciding the question before the solve is a **cost** decision:
//! a body left out keeps every guard it has.
//!
//! Entry: the tier of the units and whether the program is first-order. Exit: one
//! [`Harvest`], asked by the unit filter and by the reader of the solved state.

use super::units::Tier;
use crate::hir_analyses::relational::graph::cfg::Cfg;
use crate::hir_analyses::relational::graph::cfg_types::CallSiteRec;
use crate::hir_analyses::relational::interproc::call_world::CallWorld;

/// What is read off the solved units of one tier.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Harvest {
    /// The bounds checks alone.
    Elisions,
    /// The bounds checks, and the fault of every call that reads or writes one slot
    /// of a container.
    ElisionsAndFaults,
    /// Those, and what every call proves about its actuals.
    EveryFact,
}

impl Harvest {
    /// What the units of `tier` are read for in `world`.
    ///
    /// A callee assumes at entry what all its callers prove, and an open world never
    /// lists all of them: nobody reads what its calls prove. A container internal
    /// publishes nothing about its calls in either world.
    pub(crate) fn of(tier: Tier, world: CallWorld) -> Self {
        match (tier, world) {
            (Tier::Local, _) => Harvest::Elisions,
            (Tier::WholeProgram, CallWorld::Open) => Harvest::ElisionsAndFaults,
            (Tier::WholeProgram, CallWorld::FirstOrder) => Harvest::EveryFact,
        }
    }

    /// Whether the state at `site` is read.
    pub(crate) fn reads(self, site: &CallSiteRec) -> bool {
        match self {
            Harvest::Elisions => false,
            Harvest::ElisionsAndFaults => site.bridged_access().is_some(),
            Harvest::EveryFact => true,
        }
    }

    /// Whether anything is read off the body `scan` describes.
    pub(crate) fn reads_any_of(self, scan: &Cfg<'_>) -> bool {
        !scan.accesses().is_empty() || scan.call_sites().iter().any(|site| self.reads(site))
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, HirNodeId};

    use super::*;
    use crate::hir_analyses::relational::graph::cfg_types::ArgKeys;
    use crate::hir_analyses::relational::run::RelationalInputs;
    use crate::tests;

    const RECEIVER_SIZE: u32 = 1;
    const INDEX: u32 = 2;

    /// A call whose first argument names the size `receiver`, and whose second is
    /// the value `index`.
    fn call(receiver: Option<u32>, index: Option<u32>) -> CallSiteRec {
        CallSiteRec {
            node: 0,
            hir_node: HirNodeId::new(1),
            callee: FunctionId::new(0),
            args: vec![
                ArgKeys {
                    container_size: receiver,
                    ..ArgKeys::default()
                },
                ArgKeys {
                    own: index,
                    ..ArgKeys::default()
                },
            ],
            recv_fields: Vec::new(),
        }
    }

    #[test]
    fn test_harvest_open_world_reads_the_slot_calls_alone() {
        let harvest = Harvest::of(Tier::WholeProgram, CallWorld::Open);
        assert!(harvest.reads(&call(Some(RECEIVER_SIZE), Some(INDEX))));
        assert!(!harvest.reads(&call(Some(RECEIVER_SIZE), None)));
        assert!(!harvest.reads(&call(None, Some(INDEX))));
    }

    #[test]
    fn test_harvest_first_order_world_reads_every_call() {
        let harvest = Harvest::of(Tier::WholeProgram, CallWorld::FirstOrder);
        assert!(harvest.reads(&call(None, None)));
    }

    /// `relay` only passes a value on; `follow` keeps the guard of a slot no caller
    /// places in bounds.
    const BODIES: &str = "@inline(never)
fn relay(v : i32) : i32 { return leaf(v); }
@inline(never)
fn leaf(v : i32) : i32 { return v + 1; }
@inline(never)
fn follow(links : i32[]) : i32 { return links[links[0]]; }
";

    /// The functions of [`BODIES`] solved in a program whose `main` is `main`.
    fn solved(main: &str) -> Vec<String> {
        let mut program = tests::analyze_code_uninlined(&format!("{BODIES}{main}"));
        let inputs = RelationalInputs::of(&mut program);
        let size_ctx = inputs.size_ctx(&program);
        inputs
            .units(&program, &size_ctx, Tier::WholeProgram)
            .iter()
            .map(|unit| unit.name.clone())
            .filter(|name| ["relay", "leaf", "follow"].contains(&name.as_str()))
            .collect()
    }

    #[test]
    fn test_harvest_first_order_program_solves_a_body_for_its_calls() {
        let main = "fn main() : i32 { return relay(1) - 2; }";
        assert_eq!(solved(main), ["relay", "follow"]);
    }

    /// One indirect call opens the world, so nothing reads what `relay` proves about
    /// the value it hands to `leaf`.
    #[test]
    fn test_harvest_open_program_solves_only_the_bodies_with_a_guard_to_lift() {
        let main = "@inline(never)
fn apply(f : (i32) => i32) : i32 { return f(1); }
fn main() : i32 { return relay(1) + follow(new i32[1]) + apply(leaf) - 4; }";
        assert_eq!(solved(main), ["follow"]);
    }

    #[test]
    fn test_harvest_container_internals_read_no_call_in_either_world() {
        for world in [CallWorld::Open, CallWorld::FirstOrder] {
            let harvest = Harvest::of(Tier::Local, world);
            assert!(!harvest.reads(&call(Some(RECEIVER_SIZE), Some(INDEX))));
        }
    }
}
