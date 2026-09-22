//! Constructor inlining at the allocation site — a pre-check transform
//! that turns an owned-object graph the arena cannot otherwise reach into
//! one the existing escape / arena promotion already handles.
//!
//! ## Why it exists
//!
//! A container class that **owns** its children (`class Pair { a:Wrap;
//! b:Wrap }`) allocates them inside its constructor, where the write
//! target is `self` — a receiver parameter. The frame-escape walker
//! treats a store through a parameter receiver as escaping, so the
//! children stay `HeapAlloc` (a `malloc`/`free` pair each) even when the
//! container is provably frame-local. Arena promotion is per-function and
//! never crosses the ctor boundary, so it cannot see the pattern.
//!
//! Inlining the constructor body at the `let p = new Pair(...)` site
//! rewrites `self.a = new Wrap(...)` into `p.a = new Wrap(...)` — a store
//! through a **local** receiver, tied to the (scope-local) container. The
//! escape pass then promotes each child to `ArenaAlloc` (via the
//! synth-only-dtor guard lift), and drop-insertion elides the container's
//! now-redundant destructor. No new promotion analysis, no IPO clone: the
//! interprocedural pattern becomes the intraprocedural one already solved.
//!
//! ## Placement
//!
//! Runs in the pre-check half, **after** `synth_dtor` (needs the
//! synth-only-dtor set) and **before** `escape_promote` (the spliced
//! stores must be what the escape / arena passes see). It must not sit in
//! the post-check half where `inline_trivial` lives: a post-escape inline
//! is invisible to arena promotion.
//!
//! ## Tight gate
//!
//! Only a `let p = new C(pure args)` site whose class `C`:
//! - is a base-less, non-template, non-handle class with a **synth-only**
//!   destructor (`HirProgram::synth_dtor_classes`);
//! - has a ctor that is a straight line of `self.field = rhs`, one per
//!   field, covering every field, and nothing else;
//! - every owned-heap field's rhs is `new Child(pure args)` where `Child`
//!   has **no destructor at all** (a leaf — promoting a child that itself
//!   owns heap would leak its children once the child goes arena);
//! - every POD field's rhs is a pure leaf.
//!
//! The un-inlined `C::__ctor` stays in the program: an escaping
//! `new C(...)` (returned / stored / thrown) still calls it.

mod substitute;

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{
    CtorDisposition, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue,
    HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, NodeIdAllocator, ParamId,
    TypeId,
};

use substitute::substitute_ctor_body;

/// One inlinable constructor, snapshotted under a shared borrow of the
/// program before the mutable splicing walk begins.
struct EligibleCtor {
    /// The ctor's receiver parameter (index 0) — substituted to the
    /// container local.
    self_param: ParamId,
    /// Number of value parameters (ctor arity minus `self`) — the site's
    /// allocation must supply exactly this many arguments.
    value_param_count: usize,
    /// Clone of the ctor body's statements (the straight-line field inits).
    body: Vec<HirStmt>,
}

/// Inline every eligible owned-container constructor at its `let`-decl
/// allocation site. Records each rewritten allocation node in
/// [`HirProgram::inlined_ctor_sites`] and, on the allocation itself,
/// [`CtorDisposition::InlinedAtSite`] — so codegen skips the (now redundant)
/// ctor call.
pub(crate) fn run(program: &mut HirProgram) {
    let eligible = compute_eligible(program);
    if eligible.is_empty() {
        return;
    }
    let mut ids = program.take_node_id_allocator();
    let mut sites: HashSet<HirNodeId> = HashSet::new();
    for f in &mut program.functions {
        // A carried stdlib body had its drop/free statements placed against
        // the un-inlined shape at build time; async / native bodies have no
        // synchronous allocation-site scope. Same skips every escape pass makes.
        if f.is_native || f.is_async || f.carried_body {
            continue;
        }
        let mut splicer = Splicer {
            eligible: &eligible,
            ids: &mut ids,
            sites: &mut sites,
        };
        splicer.visit_block(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
    program.inlined_ctor_sites = sites;
}

/// Phase A — the set of classes whose constructor is safe to inline and
/// whose owned graph is arena-promotable, keyed by class id.
fn compute_eligible(program: &HirProgram) -> HashMap<TypeId, EligibleCtor> {
    // Classes carrying any destructor (user or synth). A promotable child
    // must be in neither — a child that itself owns heap would leak its
    // own children once it is arena-allocated and its dtor skipped.
    let has_dtor: HashSet<TypeId> = program.destructor_classes();

    // class → its constructor function.
    let ctor_by_class: HashMap<TypeId, &HirFunction> = program
        .functions
        .iter()
        .filter_map(|f| match f.kind {
            HirFunctionKind::Constructor { class, .. } => Some((class, f)),
            _ => None,
        })
        .collect();

    let mut out = HashMap::new();
    for (tid, def) in &program.types {
        let Some(fields) = base_less_class_fields(def) else {
            continue;
        };
        if program.stdlib_handle_classes.contains(tid) {
            continue;
        }
        // Only a synth-only-dtor container: a user dtor has observable
        // side effects the arena bulk-free would skip.
        if !program.synth_dtor_classes.contains(tid) {
            continue;
        }
        let Some(ctor) = ctor_by_class.get(tid) else {
            continue;
        };
        if ctor.is_native || ctor.is_async || ctor.carried_body {
            continue;
        }
        let HirFunctionKind::Constructor { self_param, .. } = ctor.kind else {
            continue;
        };
        if !ctor_is_inlinable(ctor, *tid, fields, self_param, &has_dtor) {
            continue;
        }
        out.insert(
            *tid,
            EligibleCtor {
                self_param,
                value_param_count: ctor.params.len().saturating_sub(1),
                body: ctor_body_as_statements(ctor),
            },
        );
    }
    out
}

/// The field list of a base-less, non-generic class or exception, or
/// `None` for anything else (a base chain / template / struct / enum is
/// out of scope for the first cut).
fn base_less_class_fields(def: &HirTypeDef) -> Option<&[axle_hir::HirField]> {
    match def {
        HirTypeDef::Class {
            fields,
            base: None,
            type_params,
            ..
        } if type_params.is_empty() => Some(fields),
        HirTypeDef::Exception {
            fields, base: None, ..
        } => Some(fields),
        _ => None,
    }
}

/// `true` when `ctor`'s body is a straight line of `self.field = rhs`,
/// one per field, covering every field, with every owned-heap field
/// initialised by a `new LeafChild(pure args)` and every POD field by a
/// pure leaf. The last init is commonly the block's tail expression
/// (an `Assign` whose unit value the void ctor discards) rather than a
/// statement — both count.
fn ctor_is_inlinable(
    ctor: &HirFunction,
    class: TypeId,
    fields: &[axle_hir::HirField],
    self_param: ParamId,
    has_dtor: &HashSet<TypeId>,
) -> bool {
    if fields.is_empty() {
        return false;
    }
    // Collect the field inits: every statement must be one, and the
    // optional tail expression (a void ctor's discarded `self.f = …`
    // value) must be one too when present.
    let mut inits: Vec<(u32, &HirExpr)> = Vec::with_capacity(fields.len());
    for stmt in &ctor.body.stmts {
        match stmt_field_init(stmt, class, self_param) {
            Some(fi) => inits.push(fi),
            None => return false,
        }
    }
    if let Some(res) = &ctor.body.result {
        match assign_field_init(res, class, self_param) {
            Some(fi) => inits.push(fi),
            None => return false,
        }
    }
    if inits.len() != fields.len() {
        return false;
    }
    let mut written = vec![false; fields.len()];
    for (index, value) in inits {
        let idx = index as usize;
        let Some(slot) = written.get_mut(idx) else {
            return false;
        };
        if *slot {
            return false;
        }
        *slot = true;
        if !rhs_is_field_init_ok(&fields[idx].ty, value, has_dtor) {
            return false;
        }
    }
    written.iter().all(|w| *w)
}

/// The ctor body as a flat statement list: its statements plus, when the
/// body ends in a tail-expression field-init, that expression re-wrapped
/// as an `Expression` statement (its unit value was discarded by the void
/// ctor anyway). Called only for a ctor `ctor_is_inlinable` accepted.
fn ctor_body_as_statements(ctor: &HirFunction) -> Vec<HirStmt> {
    let mut body = ctor.body.stmts.clone();
    if let Some(res) = &ctor.body.result {
        body.push(HirStmt::new(
            HirStmtKind::Expression((**res).clone()),
            res.span,
        ));
    }
    body
}

/// `Some((field_index, rhs))` when `stmt` is a top-level `self.field#i =
/// rhs` write of `class`, else `None`.
fn stmt_field_init(stmt: &HirStmt, class: TypeId, self_param: ParamId) -> Option<(u32, &HirExpr)> {
    let HirStmtKind::Expression(expr) = &stmt.kind else {
        return None;
    };
    assign_field_init(expr, class, self_param)
}

/// `Some((field_index, rhs))` when `expr` is a `self.field#i = rhs` write
/// of `class`, else `None`.
fn assign_field_init(
    expr: &HirExpr,
    class: TypeId,
    self_param: ParamId,
) -> Option<(u32, &HirExpr)> {
    let HirExprKind::Assign(a) = &expr.kind else {
        return None;
    };
    let HirLValue::Field {
        receiver,
        index,
        origin,
        ..
    } = &a.target
    else {
        return None;
    };
    if *origin != class || !is_self_receiver(receiver, self_param) {
        return None;
    }
    Some((*index, &a.value))
}

/// `true` when `expr` reads the constructor's receiver — the explicit
/// `self` expression or a read of the `self` parameter.
fn is_self_receiver(expr: &HirExpr, self_param: ParamId) -> bool {
    match &expr.kind {
        HirExprKind::SelfExpr => true,
        HirExprKind::Param(p) => *p == self_param,
        _ => false,
    }
}

/// `true` when the rhs of a `self.field = rhs` init is safe to inline for
/// arena promotion: an owned-heap field must be a `new LeafChild(pure
/// args)`; a POD field a pure leaf.
fn rhs_is_field_init_ok(field_ty: &HirType, value: &HirExpr, has_dtor: &HashSet<TypeId>) -> bool {
    match owned_heap_child(field_ty) {
        Some(child) => {
            let (alloc_ty, args) = match &value.kind {
                HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => (a.ty, &a.args),
                _ => return false,
            };
            // The alloc must construct exactly the field's class, and that
            // class must be a leaf (no destructor) — a child that owns heap
            // would leak its own children once arena-allocated.
            alloc_ty == child
                && !has_dtor.contains(&child)
                && args.iter().all(HirExpr::is_pure_arith_leaf)
        }
        None => value.is_pure_arith_leaf(),
    }
}

/// The class id of a `HeapOwned<class>` object field (`None` for a POD /
/// buffer / shared / borrow field). Mirrors
/// `escape::arena::frame_util::is_heap_owned_object`.
fn owned_heap_child(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::HeapOwned(inner) => inner.peel_class_id(),
        _ => None,
    }
}

/// Phase C — the splicing walk. Overriding `visit_block` (rather than
/// hand-rolling a statement walk) keeps the descent on the exhaustive
/// `HirVisitMut` machinery, so a new block-bearing statement kind is
/// covered automatically.
struct Splicer<'a> {
    eligible: &'a HashMap<TypeId, EligibleCtor>,
    ids: &'a mut NodeIdAllocator,
    sites: &'a mut HashSet<HirNodeId>,
}

impl HirVisitMut for Splicer<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        let old = mem::take(&mut block.stmts);
        let mut rebuilt = Vec::with_capacity(old.len());
        for mut stmt in old {
            let spliced = self.try_splice(&mut stmt);
            rebuilt.push(stmt);
            if let Some(body) = spliced {
                rebuilt.extend(body);
            }
        }
        block.stmts = rebuilt;
        // Descend into nested blocks (loop / if / try bodies) and the
        // decl initialisers. The spliced children are leaf allocations,
        // never themselves eligible, so no site is processed twice.
        walk_hir_block_mut(self, block);
    }
}

impl Splicer<'_> {
    /// If `stmt` is `let p = new C(pure args)` for an eligible class `C`,
    /// empty the allocation's args, record the site, and return the
    /// substituted ctor body to splice after the decl. Else `None`.
    fn try_splice(&mut self, stmt: &mut HirStmt) -> Option<Vec<HirStmt>> {
        let HirStmtKind::VariableDecl(decl) = &mut stmt.kind else {
            return None;
        };
        let container = decl.local;
        let init = decl.init.as_mut()?;
        let init_id = init.id;
        // `inlined_ctor_sites` is keyed by this allocation node's `HirNodeId`,
        // and codegen skips the ctor call for any alloc whose id is in the
        // set (`alloc/heap.rs`). `HirNodeId(0)` is the shared placeholder a
        // great many synthesised nodes carry, so recording a zero-id site
        // would make codegen skip the constructor for *every* other zero-id
        // allocation — leaving those objects' fields uninitialised (a
        // use-of-uninitialised-memory hazard). Refuse the inline rather than
        // poison the lookup: a missed arena promotion, never a miscompile.
        if init_id == HirNodeId::new(0) {
            return None;
        }
        let alloc = match &mut init.kind {
            HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => a,
            _ => return None,
        };
        // Snapshot the ctor plan, dropping the `self.eligible` borrow
        // before `self.ids` is used by substitution.
        let (self_param, body) = {
            let ec = self.eligible.get(&alloc.ty)?;
            if alloc.args.len() != ec.value_param_count {
                return None;
            }
            (ec.self_param, ec.body.clone())
        };
        // Pure args only: a param used ≠1 times would duplicate or drop a
        // side effect on substitution.
        if !alloc.args.iter().all(HirExpr::is_pure_arith_leaf) {
            return None;
        }
        let spliced = substitute_ctor_body(&body, self_param, container, &alloc.args, self.ids);
        alloc.args.clear();
        // The site's own record of what happened to its constructor. Written in
        // the same step as the splice, so an allocation whose body was inlined
        // cannot be found claiming it still owes the call.
        alloc.ctor = CtorDisposition::InlinedAtSite;
        self.sites.insert(init_id);
        Some(spliced)
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, FunctionId, HirAllocation, HirAssignExpr, HirBlock, HirExpr, HirField,
        HirLValue, HirNodeId, HirParameter, HirStmt, HirVariableDecl, LocalId, ParamId, Visibility,
    };

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn expr(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), sp(), ty, kind)
    }

    /// `self.field#index = new Wrap(param#1)` — one owned-heap field init.
    fn field_init(pair: TypeId, wrap: TypeId, index: u32) -> HirStmt {
        let target = HirLValue::Field {
            receiver: Box::new(expr(
                100 + index,
                HirType::heap_owned_class(pair),
                HirExprKind::SelfExpr,
            )),
            index,
            origin: pair,
            bytes: AccessBytes::default(),
        };
        let value = expr(
            200 + index,
            HirType::heap_owned_class(wrap),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: wrap,
                args: vec![expr(
                    300 + index,
                    HirType::I64,
                    HirExprKind::Param(ParamId::new(1)),
                )],
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        );
        HirStmt::new(
            HirStmtKind::Expression(expr(
                400 + index,
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target,
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    /// A program: `Wrap { value:i64 }` leaf, `Pair { a:Wrap; b:Wrap }`
    /// container with a straight-line ctor, and a `caller` fn holding
    /// `let p = new Pair(1, 2)`. `synth_dtor_classes` seeds `Pair`.
    fn make_program() -> HirProgram {
        let wrap = TypeId::new(0);
        let pair = TypeId::new(1);
        let mut p = HirProgram::new();
        let owned = |c| HirField {
            name: "f".into(),
            ty: HirType::heap_owned_class(c),
            span: sp(),
            visibility: Visibility::Public,
        };
        p.types.push((
            wrap,
            HirTypeDef::Class {
                name: "Wrap".into(),
                base: None,
                traits: vec![],
                fields: vec![HirField {
                    name: "value".into(),
                    ty: HirType::I64,
                    span: sp(),
                    visibility: Visibility::Public,
                }],
                methods: vec![],
                type_params: vec![],
                type_args: vec![],
                template_id: None,
                span: sp(),
                facts: Default::default(),
            },
        ));
        p.types.push((
            pair,
            HirTypeDef::Class {
                name: "Pair".into(),
                base: None,
                traits: vec![],
                fields: vec![owned(wrap), owned(wrap)],
                methods: vec![],
                type_params: vec![],
                type_args: vec![],
                template_id: None,
                span: sp(),
                facts: Default::default(),
            },
        ));
        // Pair ctor: self.a = new Wrap(v1); self.b = new Wrap(v2).
        let self_p = HirParameter::self_ptr(pair, sp());
        let vparam = |id: u32| HirParameter {
            id: ParamId::new(id),
            name: "v".into(),
            ty: HirType::I64,
            ownership: OwnershipKind::Borrowed,
            span: sp(),
            ..Default::default()
        };
        p.push_function(HirFunction {
            kind: HirFunctionKind::Constructor {
                class: pair,
                self_param: ParamId::new(0),
            },
            id: FunctionId::new(0),
            name: "Pair::__ctor".into(),
            params: vec![self_p, vparam(1), vparam(2)],
            body: HirBlock::new(
                vec![field_init(pair, wrap, 0), field_init(pair, wrap, 1)],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        // caller: let p = new Pair(1, 2);
        let alloc = expr(
            10,
            HirType::heap_owned_class(pair),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: pair,
                args: vec![
                    expr(11, HirType::I64, HirExprKind::IntLiteral(1)),
                    expr(12, HirType::I64, HirExprKind::IntLiteral(2)),
                ],
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        );
        p.push_function(HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "caller".into(),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::VariableDecl(HirVariableDecl {
                        local: LocalId::new(0),
                        name: "p".into(),
                        ty: HirType::heap_owned_class(pair),
                        init: Some(alloc),
                        mutability: Mutability::Mutable,
                    }),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        p.synth_dtor_classes.insert(pair);
        p
    }

    fn caller_stmts(p: &HirProgram) -> &[HirStmt] {
        &p.functions[1].body.stmts
    }

    #[test]
    fn test_run_owned_container_ctor_is_inlined_at_site() {
        let mut p = make_program();
        run(&mut p);
        let stmts = caller_stmts(&p);
        // Decl + two spliced field inits.
        assert_eq!(stmts.len(), 3, "ctor body spliced after the decl");
        // The allocation's args are emptied and the site recorded.
        let HirStmtKind::VariableDecl(d) = &stmts[0].kind else {
            unreachable!("first stmt stays the decl");
        };
        let init = d.init.as_ref().expect("decl keeps its init");
        let HirExprKind::HeapAlloc(a) = &init.kind else {
            unreachable!("Pair alloc stays a HeapAlloc node");
        };
        assert!(a.args.is_empty(), "ctor args are emptied on inline");
        assert!(
            p.inlined_ctor_sites.contains(&init.id),
            "the alloc site is recorded for codegen to skip the ctor call"
        );
        // Each spliced statement writes a field with an arena-promotable child.
        for s in &stmts[1..] {
            assert!(
                matches!(&s.kind, HirStmtKind::Expression(e) if matches!(e.kind, HirExprKind::Assign(_))),
                "spliced statements are field-init assignments"
            );
        }
    }

    /// The disposition on the allocation and the membership in the site set
    /// must be the same statement about the same site — that equality is what
    /// lets a reader consult the allocation alone. Both are checked on the
    /// container (spliced) and on its two children (not spliced), so a writer
    /// that stamped every allocation would fail here.
    #[test]
    fn test_run_inlined_site_disposition_agrees_with_the_site_set() {
        let mut p = make_program();
        run(&mut p);
        let seen = alloc_dispositions(&p);
        assert_eq!(
            seen.len(),
            3,
            "the container and its two spliced children are all visited"
        );
        for (id, ctor) in seen {
            let expected = if p.inlined_ctor_sites.contains(&id) {
                CtorDisposition::InlinedAtSite
            } else {
                CtorDisposition::Invoked
            };
            assert_eq!(ctor, expected, "allocation {id:?} disagrees with the set");
        }
    }

    /// A site the gate refuses keeps the default that emits the call — the
    /// direction that constructs every object exactly once. A disposition
    /// written on a refused site would run the constructor over an object no
    /// splice ever built.
    #[test]
    fn test_run_refused_site_keeps_the_invoking_default() {
        let mut p = make_program();
        p.synth_dtor_classes.clear();
        run(&mut p);
        assert!(p.inlined_ctor_sites.is_empty());
        for (_, ctor) in alloc_dispositions(&p) {
            assert_eq!(ctor, CtorDisposition::Invoked);
        }
    }

    /// Every allocation node in the program's function bodies, paired with the
    /// constructor disposition it carries.
    fn alloc_dispositions(p: &HirProgram) -> Vec<(HirNodeId, CtorDisposition)> {
        use axle_hir::visitor::{walk_hir_expr, HirVisit};
        struct C(Vec<(HirNodeId, CtorDisposition)>);
        impl HirVisit for C {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) = &e.kind {
                    self.0.push((e.id, a.ctor));
                }
                walk_hir_expr(self, e);
            }
        }
        let mut c = C(Vec::new());
        // The caller alone: the un-inlined `Pair::__ctor` still holds the
        // original child allocations, which no site set describes.
        c.visit_block(&p.functions[1].body);
        c.0
    }

    #[test]
    fn test_run_user_dtor_container_is_not_inlined() {
        // Same program, but Pair is NOT a synth-only-dtor class (e.g. it
        // declares a user `drop()`), so the gate must refuse it.
        let mut p = make_program();
        p.synth_dtor_classes.clear();
        run(&mut p);
        let stmts = caller_stmts(&p);
        assert_eq!(stmts.len(), 1, "no splice for a non-synth-dtor container");
        let HirStmtKind::VariableDecl(d) = &stmts[0].kind else {
            unreachable!("the decl is untouched");
        };
        let init = d.init.as_ref().unwrap();
        let HirExprKind::HeapAlloc(a) = &init.kind else {
            unreachable!("Pair alloc node unchanged");
        };
        assert_eq!(
            a.args.len(),
            2,
            "ctor args stay in place — ctor still called"
        );
        assert!(p.inlined_ctor_sites.is_empty(), "no site recorded");
    }

    /// B8 regression: a container allocation carrying the `HirNodeId(0)`
    /// placeholder must NOT be recorded as an inlined-ctor site. Codegen keys
    /// the ctor-skip on the node id, so a zero key would collide with every
    /// other zero-id allocation and skip *their* constructors, leaving those
    /// objects' fields uninitialised.
    #[test]
    fn test_run_zero_id_alloc_site_is_not_inlined() {
        let mut p = make_program();
        // Force the caller's Pair allocation node to the zero placeholder.
        let HirStmtKind::VariableDecl(d) = &mut p.functions[1].body.stmts[0].kind else {
            unreachable!("caller's first stmt is the decl");
        };
        d.init.as_mut().expect("decl keeps its init").id = HirNodeId::new(0);
        run(&mut p);
        let stmts = caller_stmts(&p);
        assert_eq!(stmts.len(), 1, "no splice for a zero-id alloc site");
        let HirStmtKind::VariableDecl(d) = &stmts[0].kind else {
            unreachable!("decl untouched");
        };
        let init = d.init.as_ref().expect("decl keeps its init");
        let HirExprKind::HeapAlloc(a) = &init.kind else {
            unreachable!("Pair alloc node unchanged");
        };
        assert_eq!(a.args.len(), 2, "ctor args stay — ctor still called");
        assert!(
            p.inlined_ctor_sites.is_empty(),
            "no zero-id site recorded for codegen to collide on"
        );
    }
}
