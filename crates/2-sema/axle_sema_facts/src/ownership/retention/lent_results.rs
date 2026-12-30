//! Which functions hand back an object that still belongs to one of their arguments.
//!
//! ```text
//!  fn held(s : Spare) : Card { return s.card; }          lent by input 0
//!  fn again(s : Spare) : Card { return held(s); }        lent by input 0, through `held`
//!  fn made(s : Spare) : Card { return new Card(1); }     lent by none
//!  fn first(s : Spare) : Card { return s.cards[0]; }     lent by none: see below
//! ```
//!
//! The caller reads such a result as it would read `s.card`: a look, or a loan. Giving
//! it to a new owner releases the object twice.
//!
//! # Which way it errs
//!
//! Towards **not lent**. The answer refuses programs, so it is given only where a
//! `return` was read and leads to the argument. This is the opposite of
//! [`OwnershipFacts::arguments_named_by_result`], which lists every argument the result
//! *may* name and withholds a release.
//!
//! An element (`s.cards[0]`) is not followed. The release of a slot is decided by who
//! else names its objects, so storing one elsewhere leaks at worst, and the direct
//! `h.one = s.cards[0]` compiles too.
//!
//! Entry: a program whose bodies are as the author wrote them. Exit: one set, read
//! through [`LentResults::lenders_of`].

use std::collections::{BTreeMap, HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId, ParamId};

use axle_hir::expr::{Binding, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue};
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

/// Where a value a body hands back was read from.
#[derive(Debug)]
enum Origin {
    /// An input the caller still owns, or a field of it.
    Input(usize),
    /// A local, or a field of it.
    Local(LocalId),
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
    lent: HashSet<Input>,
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
            candidates.extend((0..function.params.len()).map(|position| Input {
                function: function.id,
                position,
            }));
            bodies.insert(function.id, body);
        }
        let lent = dataflow::grow_fixpoint(&candidates, |input, lent| {
            bodies
                .get(&input.function)
                .is_some_and(|body| body.lends(input.position, lent))
        });
        Self { lent }
    }

    /// The arguments of `call` its result still belongs to.
    pub fn lenders_of<'e>(
        &self,
        call: &'e HirCallExpr,
        facts: &OwnershipFacts,
    ) -> Vec<&'e HirExpr> {
        let bodies = facts.bodies_run_by(&call.target);
        let is_lender = |position: usize| {
            let mut inputs = bodies.iter().map(|&function| Input { function, position });
            inputs.any(|input| self.lent.contains(&input))
        };
        let arguments = call.args.iter().enumerate();
        arguments
            .filter(|(position, _)| is_lender(*position))
            .map(|(_, argument)| argument)
            .collect()
    }
}

impl OwnershipFacts {
    /// Every body a call to `target` may run, none when that is not known.
    fn bodies_run_by(&self, target: &HirCallTarget) -> Vec<FunctionId> {
        self.bodies_of_a_trait_call(target)
            .unwrap_or_else(|| self.resolve(target).into_iter().collect())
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

    /// Whether some returned value leads to the input at `position`, given what is
    /// known to be `lent` by the functions it calls.
    fn lends(&self, position: usize, lent: &HashSet<Input>) -> bool {
        let mut road = Road {
            body: self,
            position,
            lent,
            passed: HashSet::new(),
        };
        self.returned.iter().any(|origin| road.leads_there(origin))
    }
}

/// The search for one input behind the values of one body.
struct Road<'b> {
    body: &'b Body,
    position: usize,
    lent: &'b HashSet<Input>,
    /// The locals already gone through: `n = n.next` leads back to `n`.
    passed: HashSet<LocalId>,
}

impl Road<'_> {
    fn leads_there(&mut self, origin: &Origin) -> bool {
        match origin {
            Origin::Input(position) => *position == self.position,
            Origin::Local(local) => self.leads_there_through(*local),
            Origin::Call { bodies, arguments } => {
                let mut arguments = arguments.iter().enumerate();
                arguments.any(|(position, origins)| {
                    self.is_lent_by_one_of(bodies, position)
                        && origins.iter().any(|origin| self.leads_there(origin))
                })
            }
        }
    }

    fn is_lent_by_one_of(&self, bodies: &[FunctionId], position: usize) -> bool {
        let mut inputs = bodies.iter().map(|&function| Input { function, position });
        inputs.any(|input| self.lent.contains(&input))
    }

    fn leads_there_through(&mut self, local: LocalId) -> bool {
        if !self.passed.insert(local) {
            return false;
        }
        let body = self.body;
        let mut given = body.locals.get(&local).into_iter().flatten();
        given.any(|origin| self.leads_there(origin))
    }
}

/// The walk that records what each local of a body is given.
struct Scan<'a> {
    function: &'a HirFunction,
    facts: &'a OwnershipFacts,
    locals: HashMap<LocalId, Vec<Origin>>,
}

impl Scan<'_> {
    /// Where each value `value` may be was read from. A new object, a literal and a
    /// read of a slot come from nowhere the caller owns.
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

    /// The inputs the result of `f`, declared by `source`, still belongs to.
    fn lent_by_f(source: &str) -> Vec<usize> {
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
                results.lent.contains(&Input { function, position })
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
            "fn f(s : Spare) : Card { return s.cards[0]; }",
        ];
        for source in given {
            assert_eq!(lent_by_f(source), [0; 0], "{source}");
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
