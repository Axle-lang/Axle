//! The functions a run can reach: a closure from the program's entry.
//!
//! Roots are what the outside world can enter: the entry point and every
//! `extern "C"` export, and under [`Roots::EnteredOrDeclaredIn`] every
//! function of one crate.
//!
//! From a reached function the closure follows the call graph — every call
//! site, each constructor an allocation runs, each destructor a release runs,
//! every arm of a trait call — then what the body names without calling
//! ([`BodyReferences`]) and what each named type brings ([`TypeEdges`]).
//!
//! The closure itself is the kernel's bounded propagation: functions and
//! types are numbered as one node space ([`NodeSpace`]) and this module only
//! says what leads out of a node ([`Edges`]).
//!
//! No answer is given, and nothing is dropped, in two cases:
//!
//! - the program has no entry point (a library, a check): every body may be
//!   somebody's entry;
//! - a reached body holds a call the resolver could not name: its target could
//!   be any function, and dropping one on a guess is the failure this pass
//!   must not have.

use axle_hir_core::ids::{CrateId, FunctionId, TypeId};

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_facts::call::edge::CallEdge;
use axle_sema_facts::call::from_hir::{self, EdgeSemantics, TraitPolicy};
use axle_sema_facts::call::trait_rows::TraitRows;
use axle_sema_kernel::dataflow::worklist::propagate_bounded;

use super::references::BodyReferences;
use super::type_edges::TypeEdges;

/// What the closure starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Roots {
    /// What the outside world can enter: the entry point and every
    /// `extern "C"` export.
    Entered,
    /// The same, and every function declared in one crate: the crate being
    /// built, whose bodies are judged whether or not anything calls them.
    EnteredOrDeclaredIn(CrateId),
}

impl Roots {
    fn holds(self, f: &HirFunction) -> bool {
        let entered = f.is_program_entry() || f.c_export;
        match self {
            Roots::Entered => entered,
            Roots::EnteredOrDeclaredIn(built) => entered || f.crate_id == built,
        }
    }
}

/// One flag per `HirProgram::functions` index.
#[derive(Debug)]
pub(super) struct ReachedSet {
    reached: Vec<bool>,
}

impl ReachedSet {
    /// The reached set of `program` from `roots`, or `None` when none can be
    /// given.
    pub(super) fn of(program: &HirProgram, roots: Roots) -> Option<Self> {
        let has_entry = program.functions.iter().any(|f| f.is_program_entry());
        if !has_entry {
            return None;
        }
        let rows = TraitRows::of(program);
        let sites = from_hir::build(
            program,
            EdgeSemantics::EverySite,
            TraitPolicy::Expand(&rows),
        )
        .ok()?;
        let edges = Edges {
            program,
            callees: sites.graph.succ(),
            types: TypeEdges::of(program),
            nodes: NodeSpace::of(program),
        };

        let seeds = program
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| roots.holds(f))
            .map(|(index, _)| edges.nodes.function_at(index));
        let mut reached =
            propagate_bounded(edges.nodes.universe(), seeds, |node| edges.out_of(node));
        reached.truncate(program.functions.len());

        let reaches_an_unnamed_target = reached
            .iter()
            .zip(&sites.unresolved)
            .filter(|(reached, _)| **reached)
            .flat_map(|(_, unresolved)| unresolved)
            .any(|edge| matches!(edge, CallEdge::UnresolvedBody));
        (!reaches_an_unnamed_target).then_some(Self { reached })
    }

    /// `true` when the function at `index` is reached.
    pub(super) fn holds(&self, index: usize) -> bool {
        self.reached.get(index).copied().unwrap_or(true)
    }
}

/// Functions and types as one node space: a function is its index in
/// `program.functions`, a type follows the last function at its id.
///
/// A number past `u32` saturates to a node outside the universe, which the
/// propagation drops: the closure then keeps less than it should, and what it
/// wrongly dropped is an undefined symbol at the link.
#[derive(Debug, Clone, Copy)]
struct NodeSpace {
    functions: usize,
    types: usize,
}

/// What a node of the space stands for.
enum Node {
    Function(usize),
    Type(TypeId),
}

impl NodeSpace {
    fn of(program: &HirProgram) -> Self {
        let types = program
            .types
            .iter()
            .map(|(id, _)| id.0 as usize + 1)
            .max()
            .unwrap_or(0);
        NodeSpace {
            functions: program.functions.len(),
            types,
        }
    }

    fn universe(self) -> usize {
        self.functions + self.types
    }

    fn function_at(self, index: usize) -> u32 {
        u32::try_from(index).unwrap_or(u32::MAX)
    }

    fn function(self, id: FunctionId) -> u32 {
        id.0
    }

    fn type_node(self, id: TypeId) -> u32 {
        self.function_at(self.functions.saturating_add(id.0 as usize))
    }

    fn decode(self, node: u32) -> Node {
        let position = node as usize;
        match position.checked_sub(self.functions) {
            None => Node::Function(position),
            Some(type_id) => Node::Type(TypeId::new(u32::try_from(type_id).unwrap_or(u32::MAX))),
        }
    }
}

/// What leads out of a node.
struct Edges<'a> {
    program: &'a HirProgram,
    /// Per function, the functions its call sites enter.
    callees: Vec<Vec<usize>>,
    types: TypeEdges,
    nodes: NodeSpace,
}

impl Edges<'_> {
    fn out_of(&self, node: u32) -> Vec<u32> {
        match self.nodes.decode(node) {
            Node::Function(index) => self.out_of_function(index),
            Node::Type(ty) => self.out_of_type(ty),
        }
    }

    /// The bodies its call sites enter, then what its body names without
    /// calling: functions taken as values, and every type a value of it has.
    fn out_of_function(&self, index: usize) -> Vec<u32> {
        let Some(function) = self.program.functions.get(index) else {
            return Vec::new();
        };
        let called = self.callees.get(index).map_or(&[][..], Vec::as_slice);
        let references = BodyReferences::of(function);
        called
            .iter()
            .map(|callee| self.nodes.function_at(*callee))
            .chain(references.functions.iter().map(|f| self.nodes.function(*f)))
            .chain(references.types.iter().map(|ty| self.nodes.type_node(*ty)))
            .collect()
    }

    /// What a named type brings: the functions codegen calls for it with no
    /// call written, and the types it names in turn.
    fn out_of_type(&self, ty: TypeId) -> Vec<u32> {
        let functions = self.types.functions_of(ty);
        let types = self.types.types_of(ty);
        functions
            .iter()
            .map(|f| self.nodes.function(*f))
            .chain(types.iter().map(|named| self.nodes.type_node(*named)))
            .collect()
    }
}
