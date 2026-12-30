//! The lending half of [`super`]: `&argument` for every argument a callee takes
//! by address.

use std::collections::HashMap;
use std::mem;

use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ParamPassing;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};

use axle_sema_facts::call::resolve::ALLOC_SELF_OFFSET;

/// The passing of every parameter a call can name, for the callees that take any
/// by address. Sparse on purpose: a program with none is not walked.
struct Callees {
    functions: HashMap<FunctionId, Vec<ParamPassing>>,
    methods: HashMap<(TypeId, MethodId), FunctionId>,
    /// A trait contract slot, `(trait, method_index)`, by the passing of the
    /// parameters after the receiver.
    contracts: HashMap<(TypeId, TraitMethodIndex), Vec<ParamPassing>>,
}

impl Callees {
    fn of(program: &HirProgram) -> Self {
        let functions: HashMap<FunctionId, Vec<ParamPassing>> = program
            .functions
            .iter()
            .filter(|f| f.has_by_address_param())
            .map(|f| (f.id, f.params.iter().map(|p| p.passing).collect()))
            .collect();
        let methods = program
            .method_functions()
            .filter(|(_, fid)| functions.contains_key(fid))
            .collect();
        let mut contracts = HashMap::new();
        for (trait_id, def) in &program.types {
            for (index, method) in TraitMethodIndex::numbered(def.contract_methods()) {
                let passing: Vec<ParamPassing> = method.params.iter().map(|p| p.passing).collect();
                if passing.contains(&ParamPassing::ByAddress) {
                    contracts.insert((*trait_id, index), passing);
                }
            }
        }
        Self {
            functions,
            methods,
            contracts,
        }
    }

    fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.contracts.is_empty()
    }

    /// The arguments `expr` hands a callee that takes some by address, with the
    /// passing of each.
    fn lending_arguments<'e>(&self, expr: &'e mut HirExpr) -> Option<Lending<'e>> {
        if let Some(constructor) = expr.allocation_ctor_fid() {
            return Some(Lending {
                passing: self.constructor_argument_passing(constructor)?,
                arguments: expr.allocation_args_mut()?,
            });
        }
        let HirExprKind::Call(call) = &mut expr.kind else {
            return None;
        };
        Some(Lending {
            passing: self.argument_passing(&call.target)?,
            arguments: &mut call.args,
        })
    }

    /// The passing of each argument written to `constructor`, by a `new` or a
    /// `super(…)`: neither writes the receiver.
    fn constructor_argument_passing(&self, constructor: FunctionId) -> Option<Vec<ParamPassing>> {
        let after_receiver = self.functions.get(&constructor)?.get(ALLOC_SELF_OFFSET..)?;
        Some(after_receiver.to_vec())
    }

    /// The passing of each argument of a call to `target`, positionally; `None`
    /// when no argument is passed by address.
    fn argument_passing(&self, target: &HirCallTarget) -> Option<Vec<ParamPassing>> {
        match target {
            HirCallTarget::Function(id) => self.functions.get(id).cloned(),
            HirCallTarget::Method { class, method } => {
                let function = self.methods.get(&(*class, *method))?;
                self.functions.get(function).cloned()
            }
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => {
                // A trait object is a class handle, never a struct's storage:
                // its receiver slot holds the pointer the handle already is.
                let after_receiver = self.contracts.get(&(*trait_id, *method_index))?;
                let mut passing = vec![ParamPassing::ByValue];
                passing.extend(after_receiver);
                Some(passing)
            }
            HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => None,
        }
    }
}

/// The arguments of one call or allocation, and how its callee takes each.
struct Lending<'e> {
    passing: Vec<ParamPassing>,
    arguments: &'e mut [HirExpr],
}

/// Wrap each by-address argument in `&`, in every function body.
pub(super) fn run(program: &mut HirProgram) {
    let callees = Callees::of(program);
    if callees.is_empty() {
        return;
    }

    let mut lender = Lender {
        callees: &callees,
        ids: program.take_node_id_allocator(),
    };

    for f in &mut program.functions {
        lender.visit_block(&mut f.body);
    }

    program.restore_node_id_allocator(lender.ids);
}

struct Lender<'a> {
    callees: &'a Callees,
    ids: NodeIdAllocator,
}

/// Takes the address of a place, minting the node that holds it.
pub(crate) struct AddressLender<'a> {
    pub(crate) ids: &'a mut NodeIdAllocator,
}

impl AddressLender<'_> {
    /// `&place`, typed as the pointer a by-address parameter's slot receives. An
    /// argument already lent, on a second run, is returned as it is.
    pub(crate) fn lend(&mut self, place: HirExpr) -> HirExpr {
        if matches!(place.kind, HirExprKind::AddrOf(_)) {
            return place;
        }
        HirExpr::new(
            self.ids.fresh(),
            place.span,
            HirType::HeapOwned(Box::new(place.ty.clone())),
            HirExprKind::AddrOf(Box::new(place)),
        )
    }
}

impl Lender<'_> {
    fn lend_by_address(&mut self, lending: Lending<'_>) {
        for (arg, passing) in lending.arguments.iter_mut().zip(lending.passing) {
            if passing == ParamPassing::ByAddress {
                let spent = HirExpr::new(arg.id, arg.span, arg.ty.clone(), HirExprKind::Error);
                let place = mem::replace(arg, spent);
                *arg = AddressLender { ids: &mut self.ids }.lend(place);
            }
        }
    }
}

impl HirVisitMut for Lender<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        walk_hir_stmt_mut(self, stmt);
        let HirStmtKind::SuperCall(call) = &mut stmt.kind else {
            return;
        };
        let base = call.base_ctor;
        let passing = base.and_then(|base| self.callees.constructor_argument_passing(base));
        if let Some(passing) = passing {
            self.lend_by_address(Lending {
                passing,
                arguments: &mut call.args,
            });
        }
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if let Some(lending) = self.callees.lending_arguments(expr) {
            self.lend_by_address(lending);
        }
    }
}
