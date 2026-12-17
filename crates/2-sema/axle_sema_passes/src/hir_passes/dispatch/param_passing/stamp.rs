//! The stamp half of [`super`]: `HirParameter::passing`, from the signature.
//!
//! Only the by-address convention is decided here. Every other parameter is left
//! by value, and [`super::read_only`] refines the struct ones its bodies allow.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ParamPassing;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

/// Whether the declaration a parameter belongs to may take it by address.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Admission {
    Admitted,
    Refused,
}

/// What the stamp reads off the program: which types are structs, and which
/// functions a `spawn` launches.
struct Stamper {
    structs: HashSet<TypeId>,
    spawned: HashSet<FunctionId>,
}

/// Stamp every function's parameters and every trait contract's parameters,
/// and hand back the functions a `spawn` launches so the read-only half does
/// not walk the bodies a second time.
///
/// The contract is stamped by the same rule as the bodies: a trait call is
/// emitted from the contract and the body it reaches is bound from its own
/// signature, so the two agree only because they ask one question.
pub(super) fn run(program: &mut HirProgram) -> HashSet<FunctionId> {
    let stamper = Stamper::of(program);

    for f in &mut program.functions {
        stamper.stamp_function(f);
    }

    for (_, def) in &mut program.types {
        if let HirTypeDef::Trait { methods, .. } = def {
            for p in methods.iter_mut().flat_map(|m| &mut m.params) {
                p.set_passing(stamper.passing_of(p, Admission::Admitted));
            }
        }
    }
    stamper.spawned
}

impl Stamper {
    fn of(program: &HirProgram) -> Self {
        Self {
            structs: program
                .types
                .iter()
                .filter(|(_, def)| matches!(def, HirTypeDef::Struct { .. }))
                .map(|(id, _)| *id)
                .collect(),
            spawned: Self::spawn_targets(program),
        }
    }

    fn stamp_function(&self, f: &mut HirFunction) {
        let admission = if f.admits_by_address_params() && !self.spawned.contains(&f.id) {
            Admission::Admitted
        } else {
            Admission::Refused
        };

        for p in &mut f.params {
            p.set_passing(self.passing_of(p, admission));
        }
    }

    /// How `p` crosses the call boundary: by address exactly when its function
    /// admits it and it is a `mut` struct.
    ///
    /// `mut` is the permission to write, so it is the only prefix that asks for
    /// the caller's storage; a plain struct parameter keeps its by-value
    /// convention, and an `own` one hands the value over.
    fn passing_of(&self, p: &HirParameter, admission: Admission) -> ParamPassing {
        let writes_through = admission == Admission::Admitted
            && p.ownership == OwnershipKind::Mutable
            && matches!(&p.ty, HirType::User(id) if self.structs.contains(id));
        if writes_through {
            ParamPassing::ByAddress
        } else {
            ParamPassing::ByValue
        }
    }

    /// The functions a `spawn` runs on a task of its own.
    ///
    /// The task owns its arguments, copied into the frame it runs from, and the
    /// launching frame may be gone before it reads them, so a task has no caller
    /// storage to write to. The function keeps its by-value convention at every
    /// call, and a `mut` struct parameter it declares writes to a copy.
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

        for l in &program.lambdas {
            launches.visit_lambda(l);
        }
        launches.targets
    }
}
