//! The functions a run can reach: a closure from the program's entry.
//!
//! Roots are what the outside world can enter: the entry point and every
//! `extern "C"` export. From a reached function the closure follows the call
//! graph — every call site, each constructor an allocation runs, each
//! destructor a release runs, every arm of a trait call — then what the body
//! names without calling ([`BodyReferences`]) and what each named type brings
//! ([`TypeEdges`]).
//!
//! No answer is given, and nothing is dropped, in two cases:
//!
//! - the program has no entry point (a library, a check): every body may be
//!   somebody's entry;
//! - a reached body holds a call the resolver could not name: its target could
//!   be any function, and dropping one on a guess is the failure this pass
//!   must not have.

use std::collections::HashSet;

use axle_hir::{FunctionId, HirProgram, TypeId};
use axle_hir_facts::call::edge::CallEdge;
use axle_hir_facts::call::from_hir::{self, EdgeSemantics, TraitPolicy};

use super::references::BodyReferences;
use super::type_edges::TypeEdges;
use crate::hir_analyses::dispatch::trait_dispatch_rows;

/// One flag per `HirProgram::functions` index.
#[derive(Debug)]
pub(super) struct ReachedSet {
    reached: Vec<bool>,
}

impl ReachedSet {
    /// The reached set of `program`, or `None` when none can be given.
    pub(super) fn of(program: &HirProgram) -> Option<Self> {
        let roots = roots_of(program);
        if roots.is_empty() {
            return None;
        }
        let rows = trait_dispatch_rows::build_by_trait(program);
        let sites = from_hir::build(
            program,
            EdgeSemantics::EverySite,
            TraitPolicy::Expand(&rows),
        )
        .ok()?;
        let callees = sites.graph.succ();
        let mut closure = Closure {
            program,
            types: TypeEdges::of(program),
            reached: vec![false; program.functions.len()],
            named_types: HashSet::new(),
            pending: Vec::new(),
        };
        roots.into_iter().for_each(|root| closure.reach(root));
        while let Some(index) = closure.pending.pop() {
            let unnamed_target = sites.unresolved[index]
                .iter()
                .any(|edge| matches!(edge, CallEdge::UnresolvedBody));
            if unnamed_target {
                return None;
            }
            callees[index]
                .iter()
                .for_each(|callee| closure.reach(*callee));
            closure.follow_references(index);
        }
        Some(Self {
            reached: closure.reached,
        })
    }

    /// `true` when the function at `index` is reached.
    pub(super) fn holds(&self, index: usize) -> bool {
        self.reached.get(index).copied().unwrap_or(true)
    }
}

/// The functions the outside world can enter, by index.
fn roots_of(program: &HirProgram) -> Vec<usize> {
    let has_entry = program.functions.iter().any(|f| f.is_program_entry());
    if !has_entry {
        return Vec::new();
    }
    program
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| f.is_program_entry() || f.c_export)
        .map(|(index, _)| index)
        .collect()
}

/// The closure being built: what is reached, what is named, what is still to
/// be walked.
struct Closure<'a> {
    program: &'a HirProgram,
    types: TypeEdges,
    reached: Vec<bool>,
    named_types: HashSet<TypeId>,
    pending: Vec<usize>,
}

impl Closure<'_> {
    fn reach(&mut self, index: usize) {
        let Some(flag) = self.reached.get_mut(index) else {
            return;
        };
        if !*flag {
            *flag = true;
            self.pending.push(index);
        }
    }

    fn reach_function(&mut self, function: FunctionId) {
        self.reach(function.0 as usize);
    }

    fn follow_references(&mut self, index: usize) {
        let references = BodyReferences::of(&self.program.functions[index]);
        references
            .functions
            .into_iter()
            .for_each(|function| self.reach_function(function));
        references
            .types
            .into_iter()
            .for_each(|ty| self.name_type(ty));
    }

    /// Name `ty` and, transitively, every type it names in turn.
    fn name_type(&mut self, ty: TypeId) {
        let mut to_name = vec![ty];
        while let Some(ty) = to_name.pop() {
            if !self.named_types.insert(ty) {
                continue;
            }
            let kept: Vec<FunctionId> = self.types.functions_of(ty).to_vec();
            kept.into_iter()
                .for_each(|function| self.reach_function(function));
            to_name.extend_from_slice(self.types.types_of(ty));
        }
    }
}
