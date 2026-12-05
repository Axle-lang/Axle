//! A library call whose generic body compares, hashes or orders a value that
//! has no machine word to do it with (E0804).
//!
//! # Pipeline role
//!
//! A read-only check over the lowered HIR, beside [`super::aggregate_equality`].
//!
//! A stdlib generic body is carried into the program and substituted per
//! instance: `ArrayList<P>.indexOf` compares two `P` with `==`, `HashSet<P>`
//! hashes one with `hash_key`, `ArrayList<P>.sort` orders two with `compare`.
//! Those operations lower to a word: a number, a string, an enum's tag, a
//! class's address. A struct, a tuple, a fixed-size array, a vector or a
//! function value has none, so codegen could not lower the instance.
//!
//! The library's author did not write the program, and an instance nobody
//! calls is never emitted, so the refusal is placed where the program reaches
//! such a body: at the user's call, through any chain of carried bodies
//! (`contains` calling `indexOf`).
//!
//! Entry: the type table is final and every carried body is substituted.
//! Exit: unchanged program; one E0804 per call site.

use std::collections::{HashMap, HashSet};

use axle_common::abi::fn_name;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{
    builtins, ArraySize, BuiltinId, CmpOp, FunctionId, HirCallTarget, HirExpr, HirExprKind,
    HirFunction, HirProgram, HirType, HirTypeDef, Reach,
};

use axle_sema_kernel::dataflow::propagate;

use crate::error::SemanticError;
use axle_hir::pretty;

/// What a carried body does to a value that cannot take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ElementOp {
    Compares,
    Hashes,
    Orders,
}

impl ElementOp {
    /// The verb the diagnostic reads.
    fn verb(self) -> &'static str {
        match self {
            ElementOp::Compares => "compares its elements with `==`",
            ElementOp::Hashes => "hashes its elements",
            ElementOp::Orders => "orders its elements",
        }
    }
}

/// The first operation a carried body cannot lower, and the operand's type.
#[derive(Debug, Clone)]
struct Unlowerable {
    op: ElementOp,
    ty: HirType,
}

/// The carried bodies that apply an operation to a value without a word,
/// directly or through another carried body they call, and why.
///
/// One value both readers share: [`check`] refuses a user call into one, and
/// [`UnemittableBodies::drop_bodies`] keeps every one of them out of codegen,
/// so an instance nobody may call is never lowered in any build.
pub(crate) struct UnemittableBodies {
    direct: HashMap<FunctionId, Unlowerable>,
    calls_of: HashMap<FunctionId, Vec<FunctionId>>,
    tainted: HashSet<u32>,
}

impl UnemittableBodies {
    /// The carried bodies of `program` codegen could not lower.
    pub(crate) fn of(program: &HirProgram) -> Self {
        let carried: Vec<&HirFunction> = program
            .functions
            .iter()
            .filter(|f| f.carried_body)
            .collect();
        let direct: HashMap<FunctionId, Unlowerable> = carried
            .iter()
            .filter_map(|f| first_unlowerable(program, f).map(|found| (f.id, found)))
            .collect();
        let calls_of: HashMap<FunctionId, Vec<FunctionId>> = carried
            .iter()
            .map(|f| (f.id, callees(program, f)))
            .collect();
        let mut callers_of: HashMap<u32, Vec<u32>> = HashMap::new();
        for (caller, callees) in &calls_of {
            for callee in callees {
                callers_of.entry(callee.0).or_default().push(caller.0);
            }
        }
        let tainted: HashSet<u32> = propagate(direct.keys().map(|f| f.0), |f| {
            callers_of.get(&f).cloned().unwrap_or_default()
        });
        Self {
            direct,
            calls_of,
            tainted,
        }
    }

    /// Strip every unemittable body to a declaration. Run once the checks
    /// passed, so no user call reaches one; a carried caller is in the set.
    pub(crate) fn drop_bodies(program: &mut HirProgram) {
        let bodies = Self::of(program);
        for f in &mut program.functions {
            if bodies.tainted.contains(&f.id.0) {
                f.set_reach(Reach::Unreached);
            }
        }
    }

    /// The operation `f` reaches, following tainted callees until one performs
    /// it. `None` for a body that reaches none.
    fn reason(&self, f: FunctionId) -> Option<&Unlowerable> {
        let mut seen = HashSet::new();
        let mut current = f;
        loop {
            if let Some(found) = self.direct.get(&current) {
                return Some(found);
            }
            if !self.tainted.contains(&current.0) || !seen.insert(current) {
                return None;
            }
            current = *self
                .calls_of
                .get(&current)?
                .iter()
                .find(|callee| self.tainted.contains(&callee.0))?;
        }
    }
}

/// Refuse every user call that reaches a carried body applying an operation to
/// a value without a word.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let reasons = UnemittableBodies::of(program);
    if reasons.direct.is_empty() {
        return;
    }
    for f in program.iter_user_functions().filter(|f| !f.carried_body) {
        let mut sites = UserCalls {
            program,
            reasons: &reasons,
            errors,
        };
        walk_hir_block(&mut sites, &f.body);
    }
    for lambda in &program.lambdas {
        let mut sites = UserCalls {
            program,
            reasons: &reasons,
            errors,
        };
        walk_hir_block(&mut sites, &lambda.body);
    }
}

/// The user call sites that reach a tainted carried body.
struct UserCalls<'a> {
    program: &'a HirProgram,
    reasons: &'a UnemittableBodies,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for UserCalls<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            let callee = self.program.resolve_call_fid(&call.target);
            if let Some((fid, found)) =
                callee.and_then(|fid| Some((fid, self.reasons.reason(fid)?)))
            {
                let callee_name = &self.program.function(fid).name;
                let ty = pretty::pretty_type(&self.program.types, &found.ty);
                self.errors.push(SemanticError::library_body_needs_a_word(
                    callee_name,
                    found.op.verb(),
                    &ty,
                    call.callee_span,
                ));
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The functions a carried body calls by name.
fn callees(program: &HirProgram, f: &HirFunction) -> Vec<FunctionId> {
    struct Callees<'p> {
        program: &'p HirProgram,
        found: Vec<FunctionId>,
    }
    impl HirVisit for Callees<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(call) = &expr.kind {
                if let Some(fid) = self.program.resolve_call_fid(&call.target) {
                    self.found.push(fid);
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut v = Callees {
        program,
        found: Vec::new(),
    };
    walk_hir_block(&mut v, &f.body);
    v.found
}

/// The first operation of `f`'s body whose operand has no word.
fn first_unlowerable(program: &HirProgram, f: &HirFunction) -> Option<Unlowerable> {
    struct Scan<'p> {
        program: &'p HirProgram,
        found: Option<Unlowerable>,
    }
    impl HirVisit for Scan<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found.is_none() {
                self.found = unlowerable_at(self.program, expr);
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut scan = Scan {
        program,
        found: None,
    };
    walk_hir_block(&mut scan, &f.body);
    scan.found
}

/// The operation `expr` applies to a value without a word, if it applies one.
#[allow(clippy::wildcard_enum_match_arm)]
fn unlowerable_at(program: &HirProgram, expr: &HirExpr) -> Option<Unlowerable> {
    match &expr.kind {
        HirExprKind::CmpBinary(cb) if matches!(cb.op, CmpOp::Eq | CmpOp::NotEq) => {
            let ty = &cb.lhs.ty;
            has_no_word(program, ty).then(|| Unlowerable {
                op: ElementOp::Compares,
                ty: ty.clone(),
            })
        }
        HirExprKind::Call(call) => {
            let HirCallTarget::Builtin(id) = call.target else {
                return None;
            };
            let op = word_operation(id)?;
            let ty = &call.args.first()?.ty;
            has_no_word(program, ty).then(|| Unlowerable { op, ty: ty.clone() })
        }
        _ => None,
    }
}

/// The element operation a builtin performs, for the builtins a generic body
/// applies to its type parameter.
fn word_operation(id: BuiltinId) -> Option<ElementOp> {
    [
        (fn_name::HASH_KEY, ElementOp::Hashes),
        (fn_name::COMPARE, ElementOp::Orders),
        (fn_name::SORT_KEY, ElementOp::Orders),
    ]
    .into_iter()
    .find(|(name, _)| builtins::id_for(name) == Some(id))
    .map(|(_, op)| op)
}

/// Whether a value of `ty` has no word to compare, hash or order: a struct
/// held by value, a tuple, a fixed-size array, a vector or a function value.
#[allow(clippy::wildcard_enum_match_arm)]
fn has_no_word(program: &HirProgram, ty: &HirType) -> bool {
    match ty.peel_ownership() {
        HirType::User(id) => matches!(program.type_def(*id), HirTypeDef::Struct { .. }),
        HirType::Array {
            size: ArraySize::Static(_),
            ..
        }
        | HirType::Tuple(_)
        | HirType::Vec { .. }
        | HirType::Function(_) => true,
        _ => false,
    }
}
