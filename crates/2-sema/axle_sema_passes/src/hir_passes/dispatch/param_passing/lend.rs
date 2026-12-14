//! The lending half of [`super`]: `&argument` for every argument a callee takes
//! by address.

use std::collections::HashMap;
use std::mem;

use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ParamPassing;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef, NodeIdAllocator};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// The passing of every parameter a call can name, for the callees that take any
/// by address. Sparse on purpose: a program with none is not walked.
struct Callees {
    functions: HashMap<FunctionId, Vec<ParamPassing>>,
    methods: HashMap<(TypeId, MethodId), FunctionId>,
    /// A trait contract slot, `(trait, method_index)`, by the passing of the
    /// parameters after the receiver.
    contracts: HashMap<(TypeId, u32), Vec<ParamPassing>>,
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
        let contracts = program
            .types
            .iter()
            .filter_map(|(id, def)| match def {
                HirTypeDef::Trait { methods, .. } => Some((*id, methods)),
                _ => None,
            })
            .flat_map(|(id, methods)| {
                methods.iter().enumerate().filter_map(move |(index, m)| {
                    let passing: Vec<ParamPassing> = m.params.iter().map(|p| p.passing).collect();
                    passing
                        .contains(&ParamPassing::ByAddress)
                        .then_some(((id, index as u32), passing))
                })
            })
            .collect();
        Self {
            functions,
            methods,
            contracts,
        }
    }

    fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.contracts.is_empty()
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

/// Wrap each by-address argument in `&`, in every function and lambda body.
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

    for l in &mut program.lambdas {
        lender.visit_lambda(l);
    }
    program.restore_node_id_allocator(lender.ids);
}

struct Lender<'a> {
    callees: &'a Callees,
    ids: NodeIdAllocator,
}

impl Lender<'_> {
    fn lend(&mut self, place: HirExpr) -> HirExpr {
        AddressLender { ids: &mut self.ids }.lend(place)
    }
}

/// Takes the address of a place, minting the node that holds it.
pub(crate) struct AddressLender<'a> {
    pub(crate) ids: &'a mut NodeIdAllocator,
}

impl AddressLender<'_> {
    /// `&place`, typed as the pointer a by-address parameter's slot receives. A
    /// place that is not a struct value, an argument already lent on a second
    /// run, is returned as it is.
    pub(crate) fn lend(&mut self, place: HirExpr) -> HirExpr {
        let HirType::User(id) = place.ty else {
            return place;
        };
        HirExpr::new(
            self.ids.fresh(),
            place.span,
            HirType::HeapOwned(Box::new(HirType::User(id))),
            HirExprKind::AddrOf(Box::new(place)),
        )
    }
}

impl HirVisitMut for Lender<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };

        let Some(passing) = self.callees.argument_passing(&call.target) else {
            return;
        };

        for (arg, passing) in call.args.iter_mut().zip(passing) {
            if passing == ParamPassing::ByAddress {
                let spent = HirExpr::new(arg.id, arg.span, arg.ty.clone(), HirExprKind::Error);
                let place = mem::replace(arg, spent);
                *arg = self.lend(place);
            }
        }
    }
}
