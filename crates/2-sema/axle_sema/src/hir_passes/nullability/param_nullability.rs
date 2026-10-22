//! Which parameters every caller hands a value that cannot be null — the
//! interprocedural half of [`super::local_nullability`].
//!
//! A `Shared<T>` parameter is `MaybeNull` by construction: a caller may pass an
//! element read out of a slot nothing wrote. When every call site passes a value
//! its own frame proves non-null (a fresh allocation, a proven local, a proven
//! parameter of its own), the parameter is `NonNull` and its refcount operations
//! drop their null test.
//!
//! The proof covers only the call sites this program holds, so it is made only for
//! a function no other kind of site can reach: called by a direct
//! `HirCallTarget::Function` at least once, never taken as a value (`FnValue`), not
//! a method (a receiver is reached through dispatch sites a `Function` target never
//! names), not exported to C, not the entry point, not native / async / a template /
//! a carried stdlib body, and with no parameter written or address-taken in the body.
//! A lambda's sites are among them: every lambda that compiles is hoisted into
//! `program.functions` (a capturing one behind its `HirClosure::fid`), and the async
//! ones left in `program.lambdas` never compile, so no stamp of theirs reaches
//! codegen.
//!
//! A caller's local is proven from its initialisers (which may read its own
//! parameters) and its parameters from *its* callers, so the proven set is the
//! greatest fixed point: start from every eligible slot, drop one any call site
//! cannot back, recompute until nothing drops
//! ([`dataflow::refine_greatest_fixpoint_batch`], one whole-program round per call).
//! A recursive call backs itself exactly as far as the outermost call does.
//!
//! A parameter wrongly `MaybeNull` costs a compare; one wrongly `NonNull` is a
//! refcount store through a null header — every refusal above runs the first way.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};
use axle_hir::{
    ExprWrite, FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue,
    HirProgram, ParamId,
};

use axle_sema_kernel::dataflow;

use super::local_nullability::{holds_non_null, non_null_locals};

/// A parameter slot: the function and the parameter's position.
pub(super) type Slot = (FunctionId, usize);

/// The parameter slots proven non-null at every call site.
pub(super) fn proven_params(program: &HirProgram) -> HashSet<Slot> {
    let taken = functions_taken_as_values(program);
    let mut called: HashSet<FunctionId> = HashSet::new();
    for f in &program.functions {
        CallSites::each(&f.body, |fid, _| {
            called.insert(fid);
        });
    }
    let slots: Vec<Slot> = program
        .functions
        .iter()
        .filter(|f| eligible(f, &taken) && called.contains(&f.id))
        .flat_map(|f| {
            let written = written_params(f);
            f.params
                .iter()
                .enumerate()
                .filter(move |(_, p)| p.ty.is_strong_refcounted() && !written.contains(&p.id))
                .map(move |(i, _)| (f.id, i))
        })
        .collect();
    let at: HashMap<Slot, usize> = slots.iter().enumerate().map(|(i, s)| (*s, i)).collect();
    let arity: HashMap<FunctionId, usize> = program
        .functions
        .iter()
        .map(|f| (f.id, f.params.len()))
        .collect();

    // One round is one whole-program walk, so the batch driver asks for every
    // verdict at once rather than re-walking per candidate. A slot no call site
    // backs — including one no site ever passes — is dropped (fail-closed).
    let survivors = dataflow::refine_greatest_fixpoint_batch(slots.len(), |active| {
        let proven: HashSet<Slot> = slots
            .iter()
            .zip(active)
            .filter_map(|(slot, &on)| on.then_some(*slot))
            .collect();
        let mut backed: Vec<Option<bool>> = vec![None; slots.len()];
        for f in &program.functions {
            let params = params_of(f, &proven);
            let locals = non_null_locals(&f.body, &params);
            CallSites::each(&f.body, |fid, args| {
                // Every slot of the callee votes at every site: a site that
                // passes no argument for it backs nothing.
                for i in 0..arity.get(&fid).copied().unwrap_or(0) {
                    let Some(&c) = at.get(&(fid, i)) else {
                        continue;
                    };
                    let ok = args
                        .get(i)
                        .is_some_and(|arg| holds_non_null(arg, &locals, &params));
                    *backed[c].get_or_insert(true) &= ok;
                }
            });
        }
        backed.into_iter().map(|b| b.unwrap_or(false)).collect()
    });
    slots
        .into_iter()
        .zip(survivors)
        .filter_map(|(slot, on)| on.then_some(slot))
        .collect()
}

/// The parameters of `f` that `proven` names.
pub(super) fn params_of(f: &HirFunction, proven: &HashSet<Slot>) -> HashSet<ParamId> {
    f.params
        .iter()
        .enumerate()
        .filter(|(i, _)| proven.contains(&(f.id, *i)))
        .map(|(_, p)| p.id)
        .collect()
}

fn eligible(f: &HirFunction, taken: &HashSet<FunctionId>) -> bool {
    !(f.is_native
        || f.is_async
        || f.async_frame.is_some()
        || f.is_template_body
        || f.carried_body
        || f.c_export
        || f.is_program_entry()
        || f.receiver_param().is_some()
        || taken.contains(&f.id))
}

/// Every function some expression names as a value — a function value, or the
/// hoisted body of a closure, which is only ever called through its env.
fn functions_taken_as_values(program: &HirProgram) -> HashSet<FunctionId> {
    let mut found = FnValues {
        functions: HashSet::new(),
    };
    for f in &program.functions {
        found.visit_block(&f.body);
    }
    found.functions
}

struct FnValues {
    functions: HashSet<FunctionId>,
}

impl HirVisit for FnValues {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::FnValue(fid) = &expr.kind {
            self.functions.insert(*fid);
        }
        if let HirExprKind::Closure(closure) = &expr.kind {
            self.functions.insert(closure.fid);
        }
        walk_hir_expr(self, expr);
    }
}

/// The parameters `f`'s body stores to or takes the address of.
fn written_params(f: &HirFunction) -> HashSet<ParamId> {
    let mut writes = ParamWrites {
        params: HashSet::new(),
    };
    writes.visit_block(&f.body);
    writes.params
}

struct ParamWrites {
    params: HashSet<ParamId>,
}

impl HirVisit for ParamWrites {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(ExprWrite::AddrOf(inner)) = expr.kind.write() {
            if let HirExprKind::Param(id) = &inner.kind {
                self.params.insert(*id);
            }
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Param(id) = lvalue {
            self.params.insert(*id);
        }
        walk_hir_lvalue(self, lvalue);
    }
}

/// The direct `Function` call sites of one body.
struct CallSites<F> {
    on_call: F,
}

impl<F: FnMut(FunctionId, &[HirExpr])> CallSites<F> {
    fn each(body: &HirBlock, on_call: F) {
        CallSites { on_call }.visit_block(body);
    }
}

impl<F: FnMut(FunctionId, &[HirExpr])> HirVisit for CallSites<F> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let HirCallTarget::Function(fid) = call.target {
                (self.on_call)(fid, &call.args);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::{HirProgram, PointerNullability};

    use crate::tests::analyze_code;

    fn param_of(program: &HirProgram, function: &str) -> PointerNullability {
        program
            .functions
            .iter()
            .find(|f| f.name == function)
            .unwrap_or_else(|| panic!("no function named {function}"))
            .params[0]
            .nullability
    }

    const CELL: &str = "class Cell {\n\
        pub(file) n : i32;\n\
        constructor(v : i32) { self.n = v; }\n\
    }\n";

    /// Every call passes a fresh allocation: the parameter is proven.
    #[test]
    fn test_param_nullability_fresh_argument_at_every_site_is_non_null() {
        let src = format!(
            "{CELL}fn read(c : Shared<Cell>) : i32 {{ return c.n; }}\n\
             fn main() : i32 {{\n\
                 let mut a : Shared<Cell> = new shared Cell(3);\n\
                 return read(a) + read(new shared Cell(4));\n\
             }}\n"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        assert_eq!(param_of(&program, "read"), PointerNullability::NonNull);
    }

    /// One call passes an element read out of an array: the slot may be one
    /// nothing wrote, so the parameter stays `MaybeNull`.
    #[test]
    fn test_param_nullability_element_argument_at_one_site_is_maybe_null() {
        let src = format!(
            "{CELL}fn read(c : Shared<Cell>) : i32 {{ return c.n; }}\n\
             fn main() : i32 {{\n\
                 let cells : Shared<Cell>[] = [new shared Cell(1)];\n\
                 let mut a : Shared<Cell> = new shared Cell(3);\n\
                 return read(a) + read(cells[0]);\n\
             }}\n"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        assert_eq!(param_of(&program, "read"), PointerNullability::MaybeNull);
    }
}
