//! The constructor-parameter half of a field count: when the count is a
//! parameter of the class's own constructor, its value lives at the
//! construction sites, not in the body — this reads them.
//!
//! The enumeration is the safety argument. A site the walk misses leaves a
//! smaller real buffer under a larger assumed count, the one direction that
//! un-guards an overrun, so every site must be here and constant or the field
//! is not folded. The function and lambda tables are the whole program because
//! a global's initialiser is a constant, never an expression tree.
//!
//! One constructor per class is the second premise. A construction site does
//! not name the constructor it calls, and a `ParamId` is per-function, so a
//! second constructor's parameter would be resolved through the first one's
//! sites — a whole-program claim read off the wrong list. A class with two is
//! therefore left unkeyed, which is what declines the fold.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{ParamId, TypeId};
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirGlobal, HirProgram};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_facts::int::const_eval::const_int;

/// What a class's construction sites say about its constructor's parameters.
pub(super) struct CtorSites {
    /// Param id → index in a construction call's user-argument list. The
    /// constructor's `params` are the injected `self` followed by the written
    /// parameters, and no written argument corresponds to `self`; the map is
    /// built by skipping the receiver's id rather than assuming it sits at
    /// `params[0]`, so a value receiver cannot shift every argument by one.
    param_arg: HashMap<ParamId, usize>,
    /// The arguments of every construction site of this class in the program,
    /// each reduced to its compile-time value or `None`. A form the walk does
    /// not name is not a site here — see the module docs on why that is the
    /// unsafe direction and is closed by excluding the class instead.
    sites: Vec<Vec<Option<i128>>>,
}

impl CtorSites {
    /// The one value every construction site supplies for the argument at
    /// `index`, or `None` when there is no site, a site omits the argument, a
    /// site's argument is not compile-time, or two sites disagree.
    fn agreed(&self, index: usize) -> Option<i128> {
        let mut agreed: Option<i128> = None;
        for site in &self.sites {
            let value = (*site.get(index)?)?;
            match agreed {
                None => agreed = Some(value),
                Some(previous) if previous == value => {}
                Some(_) => return None,
            }
        }
        agreed
    }

    /// The value of every constructor parameter `expr` reads, or `None` when a
    /// parameter it reads has no value the construction sites agree on.
    ///
    /// The map is empty for a count over no parameter — a count that is already
    /// compile-time and never reaches here. A parameter a site supplies a
    /// non-constant value for is absent for the same reason a disagreeing one
    /// is: there is no single value it holds.
    pub(super) fn values_for(&self, expr: &HirExpr) -> Option<HashMap<ParamId, i128>> {
        let mut used = UsedParams::default();
        used.visit_expr(expr);
        let mut values = HashMap::new();
        for id in used.params {
            let index = *self.param_arg.get(&id)?;
            values.insert(id, self.agreed(index)?);
        }
        Some(values)
    }
}

/// The construction-site facts of every class in `wanted` that has **one**
/// constructor. A class with no constructor has no parameter to pin, so it is
/// absent rather than empty; a class outside `wanted` is not keyed and its
/// sites are not collected; a class with two is not keyed either — see the
/// module docs on why the construction sites cannot be told apart.
pub(super) fn collect(
    program: &HirProgram,
    wanted: &HashSet<TypeId>,
) -> HashMap<TypeId, CtorSites> {
    let mut param_args: HashMap<TypeId, HashMap<ParamId, usize>> = HashMap::new();
    let mut second_ctor: HashSet<TypeId> = HashSet::new();
    for f in program.functions.iter() {
        let HirFunctionKind::Constructor { class, .. } = f.kind else {
            continue;
        };
        if !wanted.contains(&class) {
            continue;
        }
        if param_args.contains_key(&class) || second_ctor.contains(&class) {
            param_args.remove(&class);
            second_ctor.insert(class);
        } else {
            param_args.insert(class, user_param_args(f));
        }
    }
    if param_args.is_empty() {
        return HashMap::new();
    }
    let mut sites = Sites {
        globals: &program.globals,
        wanted,
        by_class: HashMap::new(),
    };
    sites.visit_program(program);
    let mut out = HashMap::new();
    for (class, param_arg) in param_args {
        let site_values = sites.by_class.remove(&class).unwrap_or_default();
        out.insert(
            class,
            CtorSites {
                param_arg,
                sites: site_values,
            },
        );
    }
    out
}

/// Param id → user-argument index, skipping the injected receiver.
fn user_param_args(ctor: &HirFunction) -> HashMap<ParamId, usize> {
    let self_id = ctor.kind.self_param();
    let mut map = HashMap::new();
    let mut index = 0;
    for p in &ctor.params {
        if Some(p.id) == self_id {
            continue;
        }
        map.insert(p.id, index);
        index += 1;
    }
    map
}

/// The parameter ids an expression reads, at any depth.
#[derive(Default)]
struct UsedParams {
    params: Vec<ParamId>,
}

impl HirVisit for UsedParams {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Param(id) = expr.kind {
            self.params.push(id);
        }
        walk_hir_expr(self, expr);
    }
}

/// Every construction of every wanted class — one entry per allocation node,
/// its arguments in source order. The walk rides [`HirVisit::visit_program`], so
/// it covers the lambda table beside the function table.
struct Sites<'a> {
    globals: &'a [HirGlobal],
    /// The classes a field is keyed for. A site of any other class is not
    /// looked at — nothing would read its entry.
    wanted: &'a HashSet<TypeId>,
    by_class: HashMap<TypeId, Vec<Vec<Option<i128>>>>,
}

impl Sites<'_> {
    fn record(&mut self, ty: TypeId, args: &[HirExpr]) {
        if !self.wanted.contains(&ty) {
            return;
        }
        let values = args.iter().map(|a| const_int(self.globals, a)).collect();
        self.by_class.entry(ty).or_default().push(values);
    }
}

impl HirVisit for Sites<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::HeapAlloc(a)
            | HirExprKind::SharedAlloc(a)
            | HirExprKind::StackAlloc(a) => self.record(a.ty, &a.args),
            HirExprKind::ArenaAlloc(a) => self.record(a.ty, &a.args),
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}
