//! The stamp half of [`super`]: `HirParameter::passing`, from the signature.
//!
//! Only the by-address convention is decided here. Every other parameter is left
//! by value, and [`super::read_only`] refines the struct ones its bodies allow.
//!
//! ```text
//!  mut p : …        ordinary function     constructor, extern "C"     launched, machine, lambda
//!  struct, tuple    &caller's value       a copy (E0793)              a copy (E0793)
//!  T[N]             &caller's value       &caller's value             a copy (E0793)
//! ```

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::ParamPassing;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTraitMethod};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

/// Which `mut` values the declaration a parameter belongs to may take by address.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Admission {
    EveryValue,
    /// The convention spreads a struct or a tuple, and an array crosses as a pointer
    /// whatever it is.
    Arrays,
    Nothing,
}

/// Reads a passing off a signature.
struct Stamper<'a> {
    program: &'a HirProgram,
    launched: &'a HashSet<FunctionId>,
}

/// The passing of every parameter of the program, in declaration order.
struct Passings {
    functions: Vec<Vec<ParamPassing>>,
    /// One list per method of every trait contract.
    contracts: Vec<Vec<ParamPassing>>,
}

/// Stamp every function's parameters and every trait contract's parameters,
/// and hand back the functions a `spawn` launches so the read-only half does
/// not walk the bodies a second time.
///
/// The contract is stamped by the same rule as the bodies: a trait call is
/// emitted from the contract and the body it reaches is bound from its own
/// signature, so the two agree only because they ask one question.
pub(super) fn run(program: &mut HirProgram) -> HashSet<FunctionId> {
    let launched = spawn_targets(program);
    let stamper = Stamper {
        program,
        launched: &launched,
    };
    let passings = stamper.passings();

    for (f, passing) in program.functions.iter_mut().zip(passings.functions) {
        stamp(&mut f.params, passing);
    }
    for (method, passing) in contract_methods_mut(program).zip(passings.contracts) {
        stamp(&mut method.params, passing);
    }
    launched
}

fn stamp(params: &mut [HirParameter], passing: Vec<ParamPassing>) {
    for (param, passing) in params.iter_mut().zip(passing) {
        param.set_passing(passing);
    }
}

fn contract_methods(program: &HirProgram) -> impl Iterator<Item = &HirTraitMethod> {
    program
        .types
        .iter()
        .flat_map(|(_, def)| def.contract_methods())
}

fn contract_methods_mut(program: &mut HirProgram) -> impl Iterator<Item = &mut HirTraitMethod> {
    program
        .types
        .iter_mut()
        .flat_map(|(_, def)| def.contract_methods_mut())
}

impl Stamper<'_> {
    fn passings(&self) -> Passings {
        let functions = self.program.functions.iter();
        Passings {
            functions: functions
                .map(|f| self.passing_of_each(&f.params, self.admission_of(f)))
                .collect(),
            contracts: contract_methods(self.program)
                .map(|m| self.passing_of_each(&m.params, Admission::EveryValue))
                .collect(),
        }
    }

    fn admission_of(&self, f: &HirFunction) -> Admission {
        if self.launched.contains(&f.id) || !f.admits_by_address_arrays() {
            return Admission::Nothing;
        }
        match f.admits_by_address_params() {
            true => Admission::EveryValue,
            false => Admission::Arrays,
        }
    }

    fn passing_of_each(&self, params: &[HirParameter], admission: Admission) -> Vec<ParamPassing> {
        params
            .iter()
            .map(|p| self.passing_of(p, admission))
            .collect()
    }

    /// How `p` crosses the call boundary: by address exactly when its name is the
    /// caller's value and its function admits it.
    ///
    /// `mut` is the permission to write, so it is the only prefix that asks for
    /// the caller's storage; a plain parameter keeps its by-value convention, and
    /// an `own` one hands the value over.
    fn passing_of(&self, p: &HirParameter, admission: Admission) -> ParamPassing {
        let admitted = match admission {
            Admission::EveryValue => true,
            Admission::Arrays => p.ty.is_static_array(),
            Admission::Nothing => false,
        };
        match admitted && self.program.writes_callers_value(p.ownership, &p.ty) {
            true => ParamPassing::ByAddress,
            false => ParamPassing::ByValue,
        }
    }
}

/// The functions a `spawn` runs on a task of its own.
///
/// The task owns its arguments, copied into the frame it runs from, and the
/// launching frame may be gone before it reads them, so a task has no caller
/// storage to write to. The function keeps its by-value convention at every
/// call, and a `mut` value it declares would be a copy, which E0793 refuses.
fn spawn_targets(program: &HirProgram) -> HashSet<FunctionId> {
    struct Launches<'a> {
        program: &'a HirProgram,
        targets: HashSet<FunctionId>,
    }
    impl HirVisit for Launches<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Spawn(spawn) = &expr.kind {
                if let HirExprKind::Call(call) = &spawn.call.kind {
                    self.targets
                        .extend(self.program.resolve_call_fid(&call.target));
                }
            }
            walk_hir_expr(self, expr);
        }
    }

    let mut launches = Launches {
        program,
        targets: HashSet::new(),
    };

    for f in &program.functions {
        launches.visit_block(&f.body);
    }

    launches.targets
}
