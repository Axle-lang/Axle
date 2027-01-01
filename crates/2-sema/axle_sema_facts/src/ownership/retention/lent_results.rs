//! Which functions hand back an object that still belongs to one of their arguments.
//!
//! ```text
//!  fn held(s : Spare) : Card { return s.card; }          lent by input 0, the object
//!  fn again(s : Spare) : Card { return held(s); }        the same, through `held`
//!  fn made(s : Spare) : Card { return new Card(1); }     lent by none
//!  fn first(s : Spare) : Card { return s.cards[0]; }     lent by input 0, a slot
//! ```
//!
//! The caller reads such a result as it would read `s.card`: a look, or a loan. Giving
//! it to a new owner releases the object twice.
//!
//! # Which way it errs
//!
//! Towards **not lent**. The answer refuses programs, so it is given only where a
//! `return` was read and leads to the argument. A call through a trait is lent when one
//! of the bodies it may run lends. This is the opposite of
//! [`OwnershipFacts::arguments_named_by_result`], which lists every argument the result
//! *may* name and withholds a release.
//!
//! # An object and a slot
//!
//! The answer says which of the two was read ([`LentPart`]), for they may not go to the
//! same places. A slot whose object is stored elsewhere is left out of the releases of
//! its array, so `h.one = first(s)` compiles as `h.one = s.cards[0]` does. A callee that
//! takes the object releases it while the slot still names it: `eat(first(s))` is
//! refused as `eat(own s.cards[0])` is.
//!
//! Entry: a program whose bodies are as the author wrote them. Exit: one set, read
//! through [`LentResults::lenders_of`].

use std::collections::{BTreeMap, HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId, ParamId};

use axle_hir::expr::{Binding, HirCallExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{DeclaredNativeResult, HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_kernel::dataflow;

use super::OwnershipFacts;

/// One input of one function, the receiver of a method being input 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Input {
    function: FunctionId,
    position: usize,
}

impl Input {
    /// Input `position` of each of `bodies`.
    fn of_each(bodies: &[FunctionId], position: usize) -> impl Iterator<Item = Self> + '_ {
        let bodies = bodies.iter();
        bodies.map(move |&function| Self { function, position })
    }
}

/// What a result is of the input it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LentPart {
    /// The input, or what a chain of fields leads to.
    Object,
    /// What a slot of one of its arrays holds.
    Slot,
}

impl LentPart {
    const ALL: [Self; 2] = [Self::Object, Self::Slot];

    /// What `outer`, read out of this part, is of the same input.
    fn then(self, outer: Self) -> Self {
        match self {
            Self::Object => outer,
            Self::Slot => Self::Slot,
        }
    }

    /// The parts of the argument at `position` that one of `bodies` hands back, by `lent`.
    fn lent_by_one_of<'a>(
        lent: &'a HashSet<Lent>,
        bodies: &'a [FunctionId],
        position: usize,
    ) -> impl Iterator<Item = Self> + 'a {
        let is_lent = move |part: Self| {
            let mut inputs = Input::of_each(bodies, position);
            inputs.any(|input| lent.contains(&Lent { input, part }))
        };
        Self::ALL.into_iter().filter(move |&part| is_lent(part))
    }
}

/// One input a function's result still belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Lent {
    input: Input,
    part: LentPart,
}

/// An argument of a call its result still belongs to.
#[derive(Debug, Clone, Copy)]
pub struct Lender<'e> {
    pub argument: &'e HirExpr,
    pub part: LentPart,
}

/// Where a value a body hands back was read from.
#[derive(Debug)]
enum Origin {
    /// An input the caller still owns, or a field of it.
    Input(usize),
    /// A local, or a field of it.
    Local(LocalId),
    /// A slot of an array, read from any of these.
    SlotOf(Vec<Origin>),
    /// The result of a call that may run any of `bodies`.
    Call {
        bodies: Vec<FunctionId>,
        /// By argument position, where each argument was read from.
        arguments: Vec<Vec<Origin>>,
    },
}

/// What one body says of its result.
#[derive(Debug, Default)]
struct Body {
    /// Where each returned value was read from.
    returned: Vec<Origin>,
    /// Where each value given to a local was read from.
    locals: HashMap<LocalId, Vec<Origin>>,
}

/// The inputs each function's result still belongs to.
#[derive(Debug, Default)]
pub struct LentResults {
    lent: HashSet<Lent>,
}

impl LentResults {
    /// Solve every function of `program`.
    ///
    /// A function's answer grows with its callees', so the least fixpoint is the set of
    /// inputs some `return` really leads to: two functions that only return each other's
    /// result lend nothing.
    pub fn of_program(program: &HirProgram, facts: &OwnershipFacts) -> Self {
        let mut bodies = BTreeMap::new();
        let mut candidates = Vec::new();
        for function in &program.functions {
            let body = match function.is_native {
                true => Body::of_native(program, function),
                false => Body::of(function, facts),
            };
            if body.returned.is_empty() {
                continue;
            }
            let inputs = (0..function.params.len()).map(|position| Input {
                function: function.id,
                position,
            });
            let parts = |input| LentPart::ALL.map(|part| Lent { input, part });
            candidates.extend(inputs.flat_map(parts));
            bodies.insert(function.id, body);
        }
        let lent = dataflow::grow_fixpoint(&candidates, |candidate, lent| {
            bodies
                .get(&candidate.input.function)
                .is_some_and(|body| body.lends(candidate, lent))
        });
        Self { lent }
    }

    /// The arguments of `call` its result still belongs to. One is listed twice when the
    /// result may be either part of it.
    pub fn lenders_of<'e>(&self, call: &'e HirCallExpr, facts: &OwnershipFacts) -> Vec<Lender<'e>> {
        let bodies = facts.bodies_run_by(&call.target);
        let arguments = call.args.iter().enumerate();
        arguments
            .flat_map(|(position, argument)| {
                let parts = LentPart::lent_by_one_of(&self.lent, &bodies, position);
                parts.map(move |part| Lender { argument, part })
            })
            .collect()
    }
}

impl Body {
    /// What a body compiled elsewhere declared of its result.
    fn of_native(program: &HirProgram, native: &HirFunction) -> Self {
        let returned = match program.declared_native_result(native.id) {
            DeclaredNativeResult::Argument(position) => vec![Origin::Input(position)],
            DeclaredNativeResult::ReceiverField => vec![Origin::Input(0)],
            DeclaredNativeResult::Minted => Vec::new(),
        };
        Self {
            returned,
            ..Self::default()
        }
    }

    /// What `function` returns, when its result is an object one owner releases.
    fn of(function: &HirFunction, facts: &OwnershipFacts) -> Self {
        if !facts.store_consumes(&function.return_type) {
            return Self::default();
        }
        let mut scan = Scan {
            function,
            facts,
            locals: HashMap::new(),
        };
        walk_hir_block(&mut scan, &function.body);
        let mut returned = Vec::new();
        function.for_each_return_value(|value| returned.extend(scan.origins_of(value)));
        Self {
            returned,
            locals: scan.locals,
        }
    }

    /// Whether some returned value is the part `candidate` names of its input, given what
    /// is known to be `lent` by the functions this body calls.
    fn lends(&self, candidate: Lent, lent: &HashSet<Lent>) -> bool {
        let mut road = Road {
            body: self,
            position: candidate.input.position,
            part: candidate.part,
            lent,
            passed: HashSet::new(),
        };
        let mut returned = self.returned.iter();
        returned.any(|origin| road.leads_there(origin, LentPart::Object))
    }
}

/// The search for one input behind the values of one body.
struct Road<'b> {
    body: &'b Body,
    position: usize,
    part: LentPart,
    lent: &'b HashSet<Lent>,
    /// The locals already gone through, and what was read out of them: `n = n.next` leads
    /// back to `n`.
    passed: HashSet<(LocalId, LentPart)>,
}

impl Road<'_> {
    /// Whether `origin` is the input, once `read` was taken out of it on the way here.
    fn leads_there(&mut self, origin: &Origin, read: LentPart) -> bool {
        match origin {
            Origin::Input(position) => *position == self.position && read == self.part,
            Origin::Local(local) => self.leads_there_through(*local, read),
            Origin::SlotOf(arrays) => self.one_leads_there(arrays, LentPart::Slot),
            Origin::Call { bodies, arguments } => {
                let mut arguments = arguments.iter().enumerate();
                arguments.any(|(position, origins)| {
                    let mut parts = LentPart::lent_by_one_of(self.lent, bodies, position);
                    parts.any(|part| self.one_leads_there(origins, part.then(read)))
                })
            }
        }
    }

    fn one_leads_there(&mut self, origins: &[Origin], read: LentPart) -> bool {
        let mut origins = origins.iter();
        origins.any(|origin| self.leads_there(origin, read))
    }

    fn leads_there_through(&mut self, local: LocalId, read: LentPart) -> bool {
        if !self.passed.insert((local, read)) {
            return false;
        }
        let given = self.body.locals.get(&local);
        given.is_some_and(|given| self.one_leads_there(given, read))
    }
}

/// The walk that records what each local of a body is given.
struct Scan<'a> {
    function: &'a HirFunction,
    facts: &'a OwnershipFacts,
    locals: HashMap<LocalId, Vec<Origin>>,
}

impl Scan<'_> {
    /// Where each value `value` may be was read from. A new object and a literal come
    /// from nowhere the caller owns.
    fn origins_of(&self, value: &HirExpr) -> Vec<Origin> {
        let leaves = value.value_leaves_through_casts();
        leaves
            .into_iter()
            .filter_map(|leaf| self.origin_of(leaf.root_of_fields()))
            .collect()
    }

    fn origin_of(&self, holder: &HirExpr) -> Option<Origin> {
        if let HirExprKind::Call(call) = &holder.kind {
            return Some(Origin::Call {
                bodies: self.facts.bodies_run_by(&call.target),
                arguments: call.args.iter().map(|arg| self.origins_of(arg)).collect(),
            });
        }
        if let HirExprKind::Index(slot) = &holder.kind {
            return Some(Origin::SlotOf(self.origins_of(&slot.receiver)));
        }
        if matches!(holder.kind, HirExprKind::SelfExpr) {
            return self.lent_input(self.function.receiver_param()?);
        }
        match Binding::named_by(holder)? {
            Binding::Local(local) => Some(Origin::Local(local)),
            Binding::Param(param) => self.lent_input(param),
        }
    }

    /// `param` as an input the caller still owns. One declared `own` is the function's:
    /// what it hands back of it is given.
    fn lent_input(&self, param: ParamId) -> Option<Origin> {
        let params = &self.function.params;
        let position = params.iter().position(|declared| declared.id == param)?;
        let is_given = params[position].ownership.retains_argument();
        (!is_given).then_some(Origin::Input(position))
    }

    fn give(&mut self, local: LocalId, value: &HirExpr) {
        let origins = self.origins_of(value);
        self.locals.entry(local).or_default().extend(origins);
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.give(decl.local, init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(local) = &assign.target {
                self.give(*local, &assign.value);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::analyze_code;

    /// Functions over a `Spare`, whose `card` is an object of its own.
    const SPARE: &str = "class Card { pub v : i32; Card(v : i32) { self.v = v; } }
trait Giver { fn give(self) : Card; }
class Spare : Giver {
    pub card : Card;
    pub cards : Card[];
    pub next : Spare | null;
    Spare() { self.card = new Card(1); self.cards = new Card[2]; self.next = null; }
    pub fn give(self) : Card { return self.card; }
}
fn held(s : Spare) : Card { return s.card; }
";

    /// The inputs the result of `f`, declared by `source`, is an object of.
    fn lent_by_f(source: &str) -> Vec<usize> {
        inputs_lent_by_f(source, LentPart::Object)
    }

    /// The inputs the result of `f`, declared by `source`, is a slot of.
    fn slots_lent_by_f(source: &str) -> Vec<usize> {
        inputs_lent_by_f(source, LentPart::Slot)
    }

    fn inputs_lent_by_f(source: &str, part: LentPart) -> Vec<usize> {
        let program = analyze_code(&format!("{SPARE}{source}")).expect("the fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let results = LentResults::of_program(&program, &facts);
        let mut functions = program.functions.iter();
        let f = functions
            .find(|function| function.name == "f")
            .expect("the fixture declares `f`");
        (0..f.params.len())
            .filter(|&position| {
                let function = f.id;
                let input = Input { function, position };
                results.lent.contains(&Lent { input, part })
            })
            .collect()
    }

    #[test]
    fn test_lent_results_a_field_handed_back_belongs_to_its_input() {
        let lent = [
            "fn f(s : Spare) : Card { return s.card; }",
            "fn f(s : Spare) : Card[] { return s.cards; }",
            "fn f(s : Spare) : Card { let c = s.card; return c; }",
            "fn f(s : Spare) : Card { let t = s; let c = t.card; return c; }",
            "fn f(s : Spare, c : bool) : Card { return c ? s.card : new Card(2); }",
            "fn f(s : Spare, c : bool) : Card { if (c) { return s.card; } return new Card(2); }",
            "fn f(s : Spare) : Card | null { return s.card; }",
            "fn f(mut s : Spare) : Card { s.card.v = 3; return s.card; }",
            "fn f(s : Spare) : Spare | null { var n = s.next; while (n != null) { n = n.next; } return n; }",
        ];
        for source in lent {
            assert_eq!(lent_by_f(source), [0], "{source}");
        }
    }

    #[test]
    fn test_lent_results_are_followed_through_the_functions_called() {
        let lent = [
            "fn f(s : Spare) : Card { return held(s); }",
            "fn f(s : Spare) : Card { return s.give(); }",
            "fn g(s : Spare) : Card { return held(s); } fn f(s : Spare) : Card { return g(s); }",
            "fn f(s : Spare) : Card { let c = held(s); return c; }",
            "fn f(s : Giver) : Card { return s.give(); }",
        ];
        for source in lent {
            assert_eq!(lent_by_f(source), [0], "{source}");
        }
    }

    #[test]
    fn test_lent_results_a_slot_handed_back_is_a_slot_of_its_input() {
        let slots = [
            "fn f(s : Spare) : Card { return s.cards[0]; }",
            "fn f(a : Card[]) : Card { return a[0]; }",
            "fn f(s : Spare) : Card { let c = s.cards[0]; return c; }",
            "fn f(s : Spare) : Card { let a = s.cards; return a[1]; }",
            "fn f(s : Spare) : Card { for (c of s.cards) { return c; } return new Card(1); }",
            "fn f(a : Spare[]) : Card { return a[0].card; }",
            "fn f(a : Card[][]) : Card[] { return a[0]; }",
            "fn f(a : Card[][]) : Card { let row = a[0]; return row[1]; }",
            "fn f(a : Spare[]) : Card { return held(a[0]); }",
            "fn all(s : Spare) : Card[] { return s.cards; } fn f(s : Spare) : Card { return all(s)[0]; }",
            "fn at(a : Card[]) : Card { return a[0]; } fn f(s : Spare) : Card { return at(s.cards); }",
            "fn at(a : Card[]) : Card { return a[0]; } fn g(s : Spare) : Card { return at(s.cards); } fn f(s : Spare) : Card { return g(s); }",
        ];
        for source in slots {
            assert_eq!(slots_lent_by_f(source), [0], "{source}");
            assert_eq!(lent_by_f(source), [0; 0], "{source}");
        }
    }

    #[test]
    fn test_lent_results_of_a_choice_may_be_both_parts() {
        let both = "fn f(s : Spare, c : bool) : Card { return c ? s.card : s.cards[0]; }";
        assert_eq!(lent_by_f(both), [0]);
        assert_eq!(slots_lent_by_f(both), [0]);
        let one_each =
            "fn f(a : Spare, b : Spare, c : bool) : Card { return c ? a.card : b.cards[0]; }";
        assert_eq!(lent_by_f(one_each), [0]);
        assert_eq!(slots_lent_by_f(one_each), [1]);
    }

    /// The array is the function's, or what it hands back was made.
    #[test]
    fn test_lent_results_a_slot_of_an_array_of_the_function_is_lent_by_none() {
        let given = [
            "fn f(s : Spare) : Card { let a = [new Card(s.card.v)]; return a[0]; }",
            "fn f(own s : Spare) : Card { return s.cards[0]; }",
            "fn f(s : Spare) : Card { return new Card(s.cards[0].v); }",
            "fn f(s : Spare) : i32 { return s.cards[0].v; }",
            "fn f(a : i32[]) : i32 { return a[0]; }",
        ];
        for source in given {
            assert_eq!(slots_lent_by_f(source), [0; 0], "{source}");
            assert_eq!(lent_by_f(source), [0; 0], "{source}");
        }
    }

    #[test]
    fn test_lent_results_name_the_right_input() {
        let second = "fn f(a : i32, s : Spare) : Card { return held(s); }";
        assert_eq!(lent_by_f(second), [1]);
        let either = "fn f(a : Spare, b : Spare, c : bool) : Card { return c ? a.card : held(b); }";
        assert_eq!(lent_by_f(either), [0, 1]);
        let read_only =
            "fn f(a : Spare, b : Spare) : Card { return a.card.v > 1 ? b.card : b.give(); }";
        assert_eq!(lent_by_f(read_only), [1]);
    }

    /// The result is the caller's, or its release is decided elsewhere.
    #[test]
    fn test_lent_results_leave_out_what_the_caller_receives() {
        let given = [
            "fn f(s : Spare) : Card { return new Card(s.card.v); }",
            "fn f(s : Spare) : Card { let c = new Card(s.card.v); return c; }",
            "fn copied(c : Card) : Card { return new Card(c.v); } fn f(s : Spare) : Card { return copied(s.card); }",
            "fn copied(c : Card) : Card { return new Card(c.v); } fn f(s : Spare) : Card { return copied(held(s)); }",
            "fn f(own s : Spare) : Card { return s.card; }",
            "fn f(s : Spare) : i32 { return s.card.v; }",
        ];
        for source in given {
            assert_eq!(lent_by_f(source), [0; 0], "{source}");
            assert_eq!(slots_lent_by_f(source), [0; 0], "{source}");
        }
    }

    /// Neither of two functions that only hand back each other's result lends anything.
    #[test]
    fn test_lent_results_of_a_closed_cycle_are_empty() {
        let cycle = "fn g(s : Spare, n : i32) : Card { return f(s, n - 1); }
fn f(s : Spare, n : i32) : Card { if (n > 0) { return g(s, n); } return new Card(n); }";
        assert_eq!(lent_by_f(cycle), [0; 0]);
        let grounded = "fn g(s : Spare, n : i32) : Card { return f(s, n - 1); }
fn f(s : Spare, n : i32) : Card { if (n > 0) { return g(s, n); } return s.card; }";
        assert_eq!(lent_by_f(grounded), [0]);
    }
}

#[cfg(test)]
mod twin_tests;
