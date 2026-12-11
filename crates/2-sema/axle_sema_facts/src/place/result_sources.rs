//! Which arguments' storage a call's result may be.
//!
//! `let d = h.cell();` binds whatever `cell` returns, and a callee that hands
//! back `self`, a field of its receiver or an element of its argument gives `d`
//! the storage of `h`. A rule about `h` — "nothing writes through it", "nothing
//! outlives its release" — that reads only the spelling `h.field` is bypassed
//! by one accessor. [`ResultSources`] states, per function, which parameters'
//! storage its result may name, so a rule about one binding follows a call.
//!
//! # What a summary says
//!
//! | Returned leaf | Source |
//! |---|---|
//! | the parameter itself, or `self` | that parameter, [`Containment::Whole`] |
//! | a field, element or pointer hop off it | that parameter, [`Containment::Inside`] |
//! | a local that may be one of those | that parameter, [`Containment::Inside`] |
//! | a call result | the callee's summary applied to its arguments |
//! | a fresh allocation, a literal | none |
//!
//! The summaries are the least fixpoint of those rows over the whole program,
//! so a chain of accessors resolves to the argument at its end.
//!
//! # Which way it errs
//!
//! A callee the program cannot name — an unresolved target, a trait slot with
//! no complete row, a function value — hands back **every argument that can name
//! storage**, [`Containment::Inside`]. A consumer that refuses on this relation
//! therefore refuses a little more than the program does, never less. A
//! bodiless native is taken to return a fresh value unless the stdlib declares
//! it returns one of its arguments whole, or a borrowed field.
//!
//! # Who reads it
//!
//! The checks that refuse a program by following a binding through a call
//! (`hir_checks::ownership`, the closeable check), which need how the result
//! sits in the argument ([`Containment`]) and where a wrong answer is a
//! refusal more or less, not a release. What the
//! release side decides from a call result (a release withheld, a temporary
//! named, an allocation kept off the frame) reads
//! [`OwnershipFacts::arguments_named_by_result`](crate::ownership::retention::OwnershipFacts::arguments_named_by_result)
//! instead, whose unknowns all answer on the leak side.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (a pure fact, no
//! stamp, no diagnostic).

use std::collections::{BTreeMap, HashMap};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, PlaceRef};
use axle_hir::program::{DeclaredNativeResult, HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::storage_names::{may_name_storage, StorageName, StorageNames};
use crate::call::trait_rows::TraitRows;
use crate::ownership::escape::for_each_value_out;

/// How a result relates to the argument whose storage it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Containment {
    /// The result is the argument's own object: releasing either ends both.
    Whole,
    /// The result lives inside the argument's storage: releasing the argument
    /// ends it, releasing it ends only itself.
    Inside,
}

impl Containment {
    /// The relation two paths to one argument leave: the stronger one.
    fn join(self, other: Containment) -> Containment {
        match (self, other) {
            (Containment::Whole, _) | (_, Containment::Whole) => Containment::Whole,
            (Containment::Inside, Containment::Inside) => Containment::Inside,
        }
    }

    /// What a result is to a binding of the caller when it is `self` to an
    /// argument and that argument is `other` to the binding: the object itself
    /// only when both are.
    pub fn through(self, other: Containment) -> Containment {
        match (self, other) {
            (Containment::Whole, Containment::Whole) => Containment::Whole,
            (Containment::Whole, Containment::Inside)
            | (Containment::Inside, Containment::Whole)
            | (Containment::Inside, Containment::Inside) => Containment::Inside,
        }
    }
}

/// `argument position → how the result relates to it`, for one function.
type Summary = BTreeMap<usize, Containment>;

/// The per-function summaries of a whole program, and the answer for a call.
pub struct ResultSources {
    /// `false` for a relation that follows no call: every query answers empty.
    follows_calls: bool,
    summaries: HashMap<FunctionId, Summary>,
    rows: TraitRows,
}

impl ResultSources {
    /// A relation that follows no call: a result names no argument.
    pub fn disabled() -> Self {
        ResultSources {
            follows_calls: false,
            summaries: HashMap::new(),
            rows: TraitRows::default(),
        }
    }

    /// The summaries of every function of `program`, solved to a fixpoint.
    ///
    /// Solved by re-summarising every body per round rather than by a
    /// worklist: a summary is a function of its callees' summaries, not a
    /// label pushed along an edge, so there is nothing a propagation engine
    /// could carry for it. Each round only adds argument positions, so the
    /// rounds are bounded by the widest summary.
    pub fn of_program(program: &HirProgram) -> Self {
        let mut sources = ResultSources {
            follows_calls: true,
            summaries: HashMap::new(),
            rows: TraitRows::of(program),
        };
        for f in program.functions.iter().filter(|f| f.is_native) {
            if let Some(summary) = declared_native_summary(program, f) {
                sources.summaries.insert(f.id, summary);
            }
        }
        let bodies: Vec<&HirFunction> = program
            .functions
            .iter()
            .filter(|f| !f.is_native && may_name_storage(program, &f.return_type))
            .collect();
        loop {
            let solved: Vec<(FunctionId, Summary)> = bodies
                .iter()
                .map(|f| (f.id, summarise(program, f, &sources)))
                .collect();
            let mut grew = false;
            for (id, summary) in solved {
                let known = sources.summaries.get(&id);
                if known.map_or(!summary.is_empty(), |old| *old != summary) {
                    sources.summaries.insert(id, summary);
                    grew = true;
                }
            }
            if !grew {
                return sources;
            }
        }
    }

    /// The arguments of `call` whose storage its result — of type `result_ty` —
    /// may be, with how.
    pub fn named_arguments<'c>(
        &self,
        program: &HirProgram,
        call: &'c HirCallExpr,
        result_ty: &HirType,
    ) -> Vec<(&'c HirExpr, Containment)> {
        if !self.follows_calls || !may_name_storage(program, result_ty) {
            return Vec::new();
        }
        let summary = match &call.target {
            HirCallTarget::Function(_) | HirCallTarget::Method { .. } => program
                .resolve_call_fid(&call.target)
                .map(|body| self.of_body(body)),
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => self
                .rows
                .bodies(*trait_id, *method_index)
                .map(|bodies| self.union_of(&bodies)),
            HirCallTarget::Indirect(_) => None,
            // Each runs no body that could hand back a view of an argument: a
            // constructor and an extern allocate or return a raw address.
            HirCallTarget::Constructor(_)
            | HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Import(_) => Some(Summary::new()),
        };
        match summary {
            Some(summary) => call
                .args
                .iter()
                .enumerate()
                .filter_map(|(at, arg)| Some((arg, *summary.get(&at)?)))
                .collect(),
            None => call
                .args
                .iter()
                .filter(|arg| may_name_storage(program, &arg.ty))
                .map(|arg| (arg, Containment::Inside))
                .collect(),
        }
    }

    fn of_body(&self, body: FunctionId) -> Summary {
        self.summaries.get(&body).cloned().unwrap_or_default()
    }

    fn union_of(&self, bodies: &[FunctionId]) -> Summary {
        let mut union = Summary::new();
        for body in bodies {
            for (at, containment) in self.of_body(*body) {
                union
                    .entry(at)
                    .and_modify(|known| *known = known.join(containment))
                    .or_insert(containment);
            }
        }
        union
    }
}

/// What the stdlib declares a native's result is, when it declares more than
/// a fresh value: one of its arguments whole, or a borrowed field.
fn declared_native_summary(program: &HirProgram, native: &HirFunction) -> Option<Summary> {
    match program.declared_native_result(native.id) {
        DeclaredNativeResult::Argument(position) => {
            Some(Summary::from([(position, Containment::Whole)]))
        }
        DeclaredNativeResult::ReceiverField => Some(opaque_native_summary(program, native)),
        DeclaredNativeResult::Minted => None,
    }
}

/// A native the stdlib declares returns a borrowed field names every argument
/// that can hold one.
fn opaque_native_summary(program: &HirProgram, native: &HirFunction) -> Summary {
    native
        .params
        .iter()
        .enumerate()
        .filter(|(_, param)| may_name_storage(program, &param.ty))
        .map(|(at, _)| (at, Containment::Inside))
        .collect()
}

/// The parameters of `f` whose storage a returned value may be, under the
/// summaries solved so far.
fn summarise(program: &HirProgram, f: &HirFunction, solved: &ResultSources) -> Summary {
    let mut summariser = Summariser {
        names: StorageNames::of_function_following(program, f, solved),
        function: f,
        summary: Summary::new(),
    };
    if let Some(tail) = &f.body.result {
        summariser.record(tail);
    }
    summariser.visit_block(&f.body);
    summariser.summary
}

/// The walk over the values a function returns.
struct Summariser<'a> {
    names: StorageNames<'a>,
    function: &'a HirFunction,
    summary: Summary,
}

impl Summariser<'_> {
    /// The argument position a binding of the body occupies, when it is a
    /// parameter.
    fn position_of(&self, name: StorageName) -> Option<usize> {
        let params = &self.function.params;
        match name {
            StorageName::Param(id) => params.iter().position(|param| param.id == id),
            StorageName::SelfValue => {
                let receiver = self.function.receiver_param()?;
                params.iter().position(|param| param.id == receiver)
            }
            StorageName::Local(_) => None,
        }
    }

    /// Fold one returned value in: each leaf of a value-position conditional
    /// names the parameters its storage may be.
    fn record(&mut self, value: &HirExpr) {
        if for_each_value_out(value, |branch| self.record(branch)) {
            return;
        }
        let leaf = value.peel_casts();
        let is_parameter = matches!(
            leaf.as_place(),
            Some(PlaceRef::Param(_) | PlaceRef::SelfExpr)
        );
        let itself = StorageName::root_of(leaf)
            .filter(|_| is_parameter)
            .and_then(|name| self.position_of(name));
        for root in self.names.storage_of(leaf) {
            let Some(at) = self.position_of(root) else {
                continue;
            };
            let containment = if itself == Some(at) {
                Containment::Whole
            } else {
                Containment::Inside
            };
            self.summary
                .entry(at)
                .and_modify(|known| *known = known.join(containment))
                .or_insert(containment);
        }
    }
}

impl HirVisit for Summariser<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.record(value);
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming;

    use super::*;
    use crate::test_support::analyze_code;

    const CLASSES: &str = "
class Cell {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
    pub fn me(self) : Cell { return self; }
    pub fn fresh(self) : Cell { return new Cell(self.n); }
    pub fn count(self) : i32 { return self.n; }
}
class Holder {
    pub cell : Cell;
    constructor(own cell : Cell) { self.cell = cell; }
    pub fn inner(self) : Cell { return self.cell; }
    pub fn deeper(self) : Cell { return self.inner(); }
    pub fn via_local(self) : Cell { let c = self.cell; return c; }
    pub fn pick(self, own other : Cell, first : bool) : Cell { return first ? self.cell : other; }
}
fn first_of(h : Holder) : Cell { return h.cell; }
fn main() : i32 { return 0; }
";

    /// The argument positions the solved summary of the function named `name`
    /// says its result may be. Read off the final HIR, where a returned value
    /// may already have been bound to a temporary, so only the positions are
    /// pinned, not how the result sits in them.
    fn positions_of(name: &str) -> Vec<usize> {
        let program: HirProgram = analyze_code(CLASSES).expect("the fixture must compile");
        let sources = ResultSources::of_program(&program);
        let suffix = format!("{}{name}", naming::LLVM_SEP);
        let function = program
            .functions
            .iter()
            .find(|f| f.name == name || f.name.ends_with(&suffix))
            .expect("the named function");
        sources.of_body(function.id).into_keys().collect()
    }

    #[test]
    fn test_a_getter_returning_self_names_its_receiver() {
        assert_eq!(positions_of("me"), vec![0]);
    }

    #[test]
    fn test_a_getter_returning_a_field_names_its_receiver() {
        assert_eq!(positions_of("inner"), vec![0]);
        assert_eq!(positions_of("first_of"), vec![0]);
    }

    #[test]
    fn test_a_getter_chain_resolves_to_the_argument_at_its_end() {
        assert_eq!(positions_of("deeper"), vec![0]);
    }

    #[test]
    fn test_a_getter_through_a_local_names_its_receiver() {
        assert_eq!(positions_of("via_local"), vec![0]);
    }

    #[test]
    fn test_a_conditional_result_names_each_branch() {
        assert_eq!(positions_of("pick"), vec![0, 1]);
    }

    #[test]
    fn test_a_getter_returning_a_fresh_object_names_no_argument() {
        assert!(positions_of("fresh").is_empty());
    }

    #[test]
    fn test_a_getter_returning_a_scalar_names_no_argument() {
        assert!(positions_of("count").is_empty());
    }

    #[test]
    fn test_join_keeps_the_stronger_relation() {
        assert_eq!(
            Containment::Inside.join(Containment::Whole),
            Containment::Whole
        );
        assert_eq!(
            Containment::Inside.join(Containment::Inside),
            Containment::Inside
        );
    }

    #[test]
    fn test_through_is_whole_only_when_both_are() {
        assert_eq!(
            Containment::Whole.through(Containment::Whole),
            Containment::Whole
        );
        assert_eq!(
            Containment::Whole.through(Containment::Inside),
            Containment::Inside
        );
        assert_eq!(
            Containment::Inside.through(Containment::Whole),
            Containment::Inside
        );
    }
}
