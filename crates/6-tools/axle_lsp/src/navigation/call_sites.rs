//! Every place a function or a method of the program is named, by callee.
//!
//! "Who uses this function" is asked once per declaration on screen, so the
//! answer is one walk that files every site under what it names, not a walk per
//! question. [`Analysis`](crate::session::analysis::Analysis) keeps the index for
//! as long as the program it was read from.
//!
//! Entry: a program. Exit: the use sites of each function, in walk order. A call
//! is filed at its callee identifier, never at the whole `f(args)`; a function
//! used as a value is filed at the name itself. A method inherited by a class and
//! called through it is a use of the method that runs. A `new T()` spells the type
//! and a trait call the contract, so neither is a use of the body.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, walk_hir_program, HirVisit};

/// The use sites of every function of one program.
#[derive(Debug, Clone, Default)]
pub struct CallSites {
    by_callee: HashMap<FunctionId, Vec<Span>>,
}

impl CallSites {
    /// The sites of `hir`, found in one walk.
    pub(crate) fn of(hir: &HirProgram) -> Self {
        let mut scan = Scan {
            hir,
            sites: Self::default(),
        };
        walk_hir_program(&mut scan, hir);
        scan.sites
    }

    /// The sites that name `function`, in walk order; empty when none does.
    pub(crate) fn naming(&self, function: FunctionId) -> &[Span] {
        self.by_callee.get(&function).map_or(&[], Vec::as_slice)
    }
}

struct Scan<'a> {
    hir: &'a HirProgram,
    sites: CallSites,
}

impl Scan<'_> {
    fn file(&mut self, callee: FunctionId, site: Span) {
        self.sites.by_callee.entry(callee).or_default().push(site);
    }
}

impl HirVisit for Scan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Call(call) => {
                if let Some(callee) = self.hir.resolve_call_fid(&call.target) {
                    self.file(callee, call.callee_span);
                }
            }
            HirExprKind::FnValue(function) => self.file(*function, expr.span),
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::analysis::analyze_once;

    const SOURCE: &str = "\
class Counter {
    pub(file) n : i32;
    constructor() { self.n = 0; }
    pub(file) fn bump(mut self) : i32 { self.n = self.n + 1; return self.n; }
}
fn twice(x : i32) : i32 { return x * 2; }
fn unused() : i32 { return 0; }
fn main() : i32 {
    var c = new Counter();
    let f = twice;
    return twice(c.bump()) + twice(1) + f(2);
}
";

    /// The text under each site of the function whose qualified name is `name`.
    fn texts_naming(source: &str, name: &str) -> Vec<String> {
        let report = analyze_once(source, "call_sites.axle");
        assert!(report.is_clean(), "{:?}", report.semantic_errors);
        let hir = &report.analysis.as_ref().expect("an analysis").hir;
        let function = hir
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the function is declared");
        CallSites::of(hir)
            .naming(function.id)
            .iter()
            .map(|site| source[site.start() as usize..site.end() as usize].to_string())
            .collect()
    }

    #[test]
    fn test_naming_counts_calls_and_function_values_at_the_identifier() {
        assert_eq!(texts_naming(SOURCE, "twice"), ["twice", "twice", "twice"]);
    }

    #[test]
    fn test_naming_a_function_nobody_calls_is_empty() {
        assert!(texts_naming(SOURCE, "unused").is_empty());
    }

    #[test]
    fn test_naming_counts_a_method_call_at_the_method_name() {
        assert_eq!(texts_naming(SOURCE, "Counter.bump"), ["bump"]);
    }

    #[test]
    fn test_naming_counts_a_call_through_a_class_that_inherits_the_method() {
        let source = "\
class Animal {
    pub(file) n : i32;
    constructor() { self.n = 4; }
    pub(file) fn legs(self) : i32 { return self.n; }
}
class Dog extends Animal { constructor() { super(); } }
fn count(d : Dog, a : Animal) : i32 { return d.legs() + a.legs(); }
fn main() : i32 { return 0; }
";
        assert_eq!(texts_naming(source, "Animal.legs"), ["legs", "legs"]);
    }
}
