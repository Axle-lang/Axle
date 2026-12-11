//! `(function, parameter)` → node number: the flattening the kernel cannot do
//! for itself.
//!
//! Entry: a [`HirProgram`]. Exit: a bijection between a function's parameter
//! slot and one `usize`, plus the explosion back into per-function rows.
//!
//! # Translation, not engine
//!
//! Two interprocedural fixpoints run over parameter positions rather than
//! functions — "does this callee park this parameter somewhere that outlives
//! the call" and "can this callee act on a bound for this parameter". Both are
//! solved by the kernel, which walks a graph of bare `u32` nodes and never
//! learns what one stands for (R-09): the first by
//! [`axle_sema_kernel::dataflow::propagate_joined`], because what it carries is
//! a rung rather than a bit, and the second by
//! [`axle_sema_kernel::dataflow::propagate`].
//!
//! Turning a `(function, parameter)` pair into such a node, and reading the
//! result back, is the part that must live on the Axle side; this module is
//! that part and carries no iteration of its own.

use std::collections::HashSet;
use std::ops::Range;

use axle_hir::program::HirProgram;

use axle_sema_kernel::graph::cfg::{CfgError, CfgGraph};

/// One row of parameter flags per function, in `program.functions` order.
pub type ParamRows = Vec<Vec<bool>>;

/// The `(function, parameter) ↔ node` index.
#[derive(Debug)]
pub struct ParamIndex {
    /// Start of each function's block of parameters, plus a final end marker.
    base: Vec<usize>,
}

impl ParamIndex {
    /// Index every parameter of every function.
    pub fn new(program: &HirProgram) -> Self {
        let mut base = Vec::with_capacity(program.functions.len() + 1);
        let mut acc = 0;
        for f in &program.functions {
            base.push(acc);
            acc += f.params.len();
        }
        base.push(acc);
        Self { base }
    }

    /// The number of nodes — every parameter of every function.
    ///
    /// `base` always carries its final end marker ([`Self::new`] pushes it
    /// unconditionally) and the field is private, so the fallback is
    /// unreachable; it reads 0 for the empty index, which is the same answer.
    pub fn len(&self) -> usize {
        self.base.last().copied().unwrap_or(0)
    }

    /// `true` for a program whose functions take no parameter at all.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The node for one parameter of one function.
    ///
    /// `function_node` is a **position** in `program.functions`, not a
    /// `FunctionId.0` — the table is built by enumerating that vector. The two
    /// agree because ids are minted densely, and a caller holding an id
    /// converts it through
    /// [`FunctionIndex`](crate::call::resolve::FunctionIndex) rather than
    /// passing it here.
    ///
    /// `None` for a parameter index the function does not have — an argument
    /// count that disagrees with the callee's arity, which a mis-resolved
    /// target or a variadic native shim produces.
    ///
    /// **The `None` is propagated, never defaulted**, and the caller must say
    /// what it does with it, because the two callers lose opposite things: a
    /// dropped edge costs `param::store_away` a *retention* (the caller then
    /// releases a block the callee still holds — a double free) and costs
    /// `assume_utility` a *bound* (a slower binary). Answering a node number
    /// here would put the fact on some other parameter, which is worse than
    /// both.
    pub fn of(&self, function_node: usize, param: usize) -> Option<usize> {
        let start = *self.base.get(function_node)?;
        let end = *self.base.get(function_node + 1)?;
        (start + param < end).then_some(start + param)
    }

    /// The nodes of every parameter of one function, in declaration order.
    ///
    /// `function_node` is a position in `program.functions`, as for
    /// [`Self::of`]. A position the program does not hold has no parameter,
    /// so its block is empty.
    pub fn nodes_of(&self, function_node: usize) -> Range<usize> {
        let start = self.base.get(function_node).copied();
        let end = self.base.get(function_node.saturating_add(1)).copied();
        match (start, end) {
            (Some(start), Some(end)) => start..end,
            _ => 0..0,
        }
    }

    /// Explode a node set back into one row of flags per function.
    pub fn explode(&self, marked: &HashSet<u32>) -> ParamRows {
        self.base
            .windows(2)
            .map(|w| (w[0]..w[1]).map(|n| marked.contains(&(n as u32))).collect())
            .collect()
    }

    /// Explode a rung per node back into one row per function — the sibling of
    /// [`Self::explode`] for a saturation that answers with a value at every
    /// node rather than with the set of nodes it reached.
    ///
    /// A node the slice does not reach reads as `T::default()`, which for a
    /// lattice is its bottom rung and therefore the same answer as "nothing was
    /// proven here".
    ///
    /// Unreachable: the slice is what the kernel returned for a
    /// universe of [`Self::len`], and `base` is what produced that length.
    pub fn explode_labels<T: Clone + Default>(&self, labels: &[T]) -> Vec<Vec<T>> {
        self.base
            .windows(2)
            .map(|w| {
                (w[0]..w[1])
                    .map(|n| labels.get(n).cloned().unwrap_or_default())
                    .collect()
            })
            .collect()
    }
}

/// Build the parameter-flow graph: one node per parameter of every function,
/// no edges yet.
///
/// A `CfgGraph<()>` — not a wrapper around one. Callers hold the kernel type
/// and call `add_edge` / `succ` on it directly, because a type whose methods
/// only forward hides which guarantees are the kernel's and invites one that
/// does not forward.
///
/// The payload is `()`: unlike a call node, a parameter node carries nothing
/// beyond its position, which [`ParamIndex`] already decodes.
///
/// What the kernel graph buys over a hand-built table is the validation —
/// `add_edge` refuses a node no `push` minted and leaves the graph untouched,
/// where indexing panics on a bad source and silently accepts a bad target as
/// an edge into nothing.
///
/// An edge `from → to` means "`to` inherits whatever is proven of `from`" —
/// the callee's parameter to the caller's, for both fixpoints that run here.
/// It is recorded as `add_edge(from, to)`, so [`CfgGraph::succ`] is the
/// inheritance direction the kernel's `propagate` and `propagate_joined` walk.
///
/// # Errors
/// [`CfgError`] when the index is wider than the graph can hold. It cannot
/// happen — every node comes from `index.len()` — and it is propagated rather
/// than swallowed because a short graph and a full-length [`ParamIndex`] would
/// disagree silently: `explode` iterates the index, so a parameter the graph
/// never held would read as "nothing proven" rather than as a missing answer.
pub fn param_flow_graph(index: &ParamIndex) -> Result<CfgGraph<()>, CfgError> {
    let mut cfg = CfgGraph::new();
    for _ in 0..index.len() {
        cfg.push((), &[])?;
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::analyze_code;

    /// Two functions of two and one parameters flatten to nodes 0,1 and 2 —
    /// contiguous, in `program.functions` order, with nothing between them.
    /// A gap here would silently attribute one function's fact to another's
    /// parameter.
    #[test]
    fn test_param_index_numbers_every_parameter_contiguously() {
        let src = "fn two(a : i64, b : i64) : void {}\nfn one(c : i64) : void {}\n";
        let hir = analyze_code(src).expect("the guard program must compile");
        let index = ParamIndex::new(&hir);

        let two = hir
            .functions
            .iter()
            .position(|f| f.name == "two")
            .expect("`two`");
        let one = hir
            .functions
            .iter()
            .position(|f| f.name == "one")
            .expect("`one`");

        let a = index.of(two, 0).expect("`two`'s first parameter");
        let b = index.of(two, 1).expect("`two`'s second parameter");
        let c = index.of(one, 0).expect("`one`'s only parameter");
        assert_eq!(b, a + 1, "a function's parameters are adjacent");
        assert_ne!(c, a);
        assert_ne!(c, b);
        assert!(index.len() >= 3);
    }

    /// A function's block is the nodes `of` answers for each of its
    /// parameters, in order, and a position past the table has none.
    #[test]
    fn test_param_index_nodes_of_a_function_are_its_parameters_in_order() {
        let src = "fn two(a : i64, b : i64) : void {}\nfn none() : void {}\n";
        let hir = analyze_code(src).expect("the guard program must compile");
        let index = ParamIndex::new(&hir);
        for (position, f) in hir.functions.iter().enumerate() {
            let expected: Vec<usize> = (0..f.params.len())
                .map(|param| index.of(position, param).expect("a declared parameter"))
                .collect();
            let block: Vec<usize> = index.nodes_of(position).collect();
            assert_eq!(block, expected);
        }
        assert!(index.nodes_of(hir.functions.len()).is_empty());
        assert!(index.nodes_of(usize::MAX).is_empty());
    }

    /// The refusal that matters: a parameter index the function does not have.
    /// Answering a node number would land the fact on some *other* function's
    /// parameter, which is worse than answering nothing — so `of` says `None`
    /// and each caller states what it loses.
    #[test]
    fn test_param_index_refuses_a_parameter_the_function_does_not_have() {
        let src = "fn one(c : i64) : void {}\n";
        let hir = analyze_code(src).expect("the guard program must compile");
        let index = ParamIndex::new(&hir);
        let one = hir
            .functions
            .iter()
            .position(|f| f.name == "one")
            .expect("`one`");

        assert!(index.of(one, 0).is_some());
        assert_eq!(
            index.of(one, 1),
            None,
            "arity is one, position 1 does not exist"
        );
        assert_eq!(index.of(one, 99), None);
    }

    /// An out-of-range function index answers `None` rather than indexing into
    /// the next function's block.
    #[test]
    fn test_param_index_refuses_an_unknown_function() {
        let hir = analyze_code("fn f(a : i64) : void {}\n").expect("compiles");
        let index = ParamIndex::new(&hir);
        assert_eq!(index.of(hir.functions.len(), 0), None);
        assert_eq!(index.of(usize::MAX, 0), None);
    }

    /// `explode` puts each mark back on the parameter it came from, and a
    /// function with no parameters gets an empty row rather than being skipped
    /// — the rows are read positionally against `program.functions`.
    #[test]
    fn test_param_index_explode_returns_one_row_per_function_in_order() {
        let src = "fn two(a : i64, b : i64) : void {}\nfn none() : void {}\n";
        let hir = analyze_code(src).expect("the guard program must compile");
        let index = ParamIndex::new(&hir);
        let two = hir
            .functions
            .iter()
            .position(|f| f.name == "two")
            .expect("`two`");
        let none = hir
            .functions
            .iter()
            .position(|f| f.name == "none")
            .expect("`none`");

        let mut marked = HashSet::new();
        marked.insert(index.of(two, 1).expect("second parameter") as u32);

        let rows = index.explode(&marked);
        assert_eq!(rows.len(), hir.functions.len(), "one row per function");
        assert_eq!(rows[two], vec![false, true], "only the marked position");
        assert!(rows[none].is_empty(), "no parameters, no flags");
    }

    /// The label-valued sibling puts each rung back on the parameter it came
    /// from, in node order — the pairing a saturation carrying a rung rather
    /// than a bit reads its answer through.
    #[test]
    fn test_param_index_explode_labels_returns_one_row_per_function_in_order() {
        let src = "fn two(a : i64, b : i64) : void {}\nfn none() : void {}\n";
        let hir = analyze_code(src).expect("the guard program must compile");
        let index = ParamIndex::new(&hir);
        let two = hir
            .functions
            .iter()
            .position(|f| f.name == "two")
            .expect("`two`");
        let none = hir
            .functions
            .iter()
            .position(|f| f.name == "none")
            .expect("`none`");

        let mut labels = vec![0u8; index.len()];
        labels[index.of(two, 0).expect("first parameter")] = 1;
        labels[index.of(two, 1).expect("second parameter")] = 2;

        let rows = index.explode_labels(&labels);
        assert_eq!(rows.len(), hir.functions.len(), "one row per function");
        assert_eq!(
            rows[two],
            vec![1, 2],
            "each rung lands on its own parameter"
        );
        assert!(rows[none].is_empty(), "no parameters, no rungs");
    }

    /// A slice shorter than the index reads as the bottom rung rather than
    /// panicking: the label a node never received is the one that claims
    /// nothing, which is the safe answer for a node the saturation skipped.
    #[test]
    fn test_param_index_explode_labels_reads_a_missing_node_as_the_bottom_rung() {
        let hir = analyze_code("fn two(a : i64, b : i64) : void {}\n").expect("compiles");
        let index = ParamIndex::new(&hir);
        let two = hir
            .functions
            .iter()
            .position(|f| f.name == "two")
            .expect("`two`");
        // Long enough to reach `two`'s first parameter and no further, so the
        // second one is the node the slice never covered.
        let first = index.of(two, 0).expect("first parameter");
        let mut labels = vec![0u8; first];
        labels.push(7);
        let rows = index.explode_labels(&labels);
        assert_eq!(
            rows[two],
            vec![7, 0],
            "the node past the slice claims nothing"
        );
    }

    /// The graph is exactly as wide as the index, so every parameter has a
    /// node and `explode` can never read past what the graph held.
    #[test]
    fn test_param_flow_graph_holds_one_node_per_parameter() {
        let src = "fn two(a : i64, b : i64) : void {}\nfn one(c : i64) : void {}\n";
        let hir = analyze_code(src).expect("the guard program must compile");
        let index = ParamIndex::new(&hir);
        let graph = param_flow_graph(&index).expect("one node per parameter");
        assert_eq!(graph.node_count(), index.len());
    }

    /// An edge into a node the graph never minted is refused, and the graph is
    /// left untouched — the guarantee a hand-built `Vec<Vec<usize>>` does not
    /// have, where a bad source panics and a bad target is accepted as an edge
    /// into nothing.
    #[test]
    fn test_param_flow_graph_refuses_an_edge_to_an_unminted_node() {
        let hir = analyze_code("fn f(a : i64) : void {}\n").expect("compiles");
        let index = ParamIndex::new(&hir);
        let mut graph = param_flow_graph(&index).expect("built");
        let past_the_end = index.len();

        assert!(graph.add_edge(0, past_the_end).is_err());
        assert!(graph.add_edge(past_the_end, 0).is_err());
        assert!(
            graph.succ().iter().all(|s| s.is_empty()),
            "a refused edge leaves the graph as it found it"
        );
    }
}
