//! Constructor inlining at the allocation site.
//!
//! A pre-check transform that splices `C`'s constructor body in at a
//! `let p = new C(...)` site, turning its `self.field = new Child(..)` stores
//! into local-receiver stores the escape / arena promotion already handles —
//! no new promotion analysis, no IPO clone.
//!
//! Entry: after `synth_destructors`, before `escape_promote`, never post-check (a
//! post-escape inline is invisible to arena promotion, so the child would stay
//! on the heap).
//!
//! # The gate
//!
//! Narrow on purpose, because the splice must preserve the constructor's semantics
//! exactly: the class shape, the constructor's shape and the leaf-child rule all
//! have to hold, and [`substitute`] rewrites the ctor's parameters to the call's
//! arguments at the site. Anything outside the gate is left as a call, so the
//! un-inlined `C::__ctor` stays in the program for an escaping `new C(...)` and
//! for every site the gate refuses.
//!
//! A constructor that declares what it throws is inside the gate only for a
//! container nothing outlives. The spliced stores run in the caller with no
//! constructor call around them, so a child that raises leaves the container a
//! named local half built: the scope's release frees what was written (the block
//! is zeroed, because a raising constructor never proves it writes every field),
//! and the unwind edge replays that release. A container that escapes has no such
//! release, so its block and the children already stored in it would leak; the
//! call owns that edge (it frees what it built and the block it abandoned), and
//! an escaping container gains nothing from the splice, which exists for the
//! promotions.
//!
//! # Why it is a pre-check row
//!
//! The splice must run before `escape_promote` for promotion to see the inlined
//! stores; a post-check inline would leave every child on the heap even though the
//! container is stack-confined. It sits after `synth_destructors`, so the synthesised
//! destructor of the class it inlines into is already in place.

mod substitute;

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{CtorDisposition, DtorOrigin, FpMode, HirFunctionKind};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef, NodeIdAllocator};
use axle_hir::query::CarriedFloatMode;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};

use substitute::CtorSubst;

use super::float_mode::OpenedSite;
use crate::hir_passes::escape;

/// Whether a constructor declares what it throws.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CtorThrows {
    /// The constructor's own signature lists an exception, so the stores spliced
    /// from its body can raise in the caller.
    Declared,
    /// Nothing the body does can raise.
    Never,
}

/// One inlinable constructor, snapshotted under a shared borrow of the
/// program before the mutable splicing walk begins.
struct EligibleCtor {
    /// Whether the spliced stores can raise.
    throws: CtorThrows,
    /// The ctor's receiver parameter (index 0) — substituted to the
    /// container local.
    self_param: ParamId,
    /// Number of value parameters (ctor arity minus `self`) — the site's
    /// allocation must supply exactly this many arguments.
    value_param_count: usize,
    /// The float mode the spliced stores have to be emitted under.
    float_mode: CarriedFloatMode,
    /// Clone of the ctor body's statements (the straight-line field inits).
    body: Vec<HirStmt>,
}

/// Inline every eligible owned-container constructor at its `let`-decl
/// allocation site. Stamps [`CtorDisposition::InlinedAtSite`] on the allocation
/// itself, so codegen skips the (now redundant) ctor call and every later sema
/// pass reads the site's own record of what happened to it.
pub(crate) fn run(program: &mut HirProgram) {
    let eligible = compute_eligible(program);
    if eligible.is_empty() {
        return;
    }
    let escaping = escaping_sites_of_raising_constructors(program, &eligible);
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_rewritable_functions_mut() {
        let mut splicer = Splicer {
            eligible: &eligible,
            escaping: &escaping,
            caller_mode: f.fp_mode,
            ids: &mut ids,
        };
        splicer.visit_block(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
}

/// The allocations whose value outlives its scope, asked only when some eligible
/// constructor raises: the walk is a program-wide analysis, paid for by a program
/// that has a use for it.
fn escaping_sites_of_raising_constructors(
    program: &HirProgram,
    eligible: &HashMap<FunctionId, EligibleCtor>,
) -> HashSet<HirNodeId> {
    let any_raises = eligible
        .values()
        .any(|ctor| ctor.throws == CtorThrows::Declared);
    match any_raises {
        true => escape::escaping_allocations(program),
        false => HashSet::new(),
    }
}

/// Phase A — the set of constructors whose class is safe to inline and whose
/// owned graph is arena-promotable, keyed by the constructor's [`FunctionId`].
///
/// Keyed by the ctor, not the class: a class may declare several constructors,
/// and a site runs exactly one of them. Keying by class and gating on arity
/// would splice whichever body the map happened to hold — for two constructors of
/// the same arity, the wrong one, over an object the site then believes built.
fn compute_eligible(program: &HirProgram) -> HashMap<FunctionId, EligibleCtor> {
    // Classes carrying any destructor (user or synth). A promotable child
    // must be in neither — a child that itself owns heap would leak its
    // own children once it is arena-allocated and its dtor skipped.
    let has_dtor: HashSet<TypeId> = program.destructor_classes();

    let mut out = HashMap::new();
    for ctor in program.functions.iter() {
        let HirFunctionKind::Constructor { class, self_param } = ctor.kind else {
            continue;
        };
        if program.stdlib_handle_classes.contains(&class) {
            continue;
        }
        let Some(def) = program.try_type_def(class) else {
            continue;
        };
        let Some(fields) = base_less_class_fields(def) else {
            continue;
        };
        // Only a synth-only-dtor container: a user dtor has observable
        // side effects the arena bulk-free would skip.
        if !def
            .class_facts()
            .is_some_and(|f| matches!(f.dtor, DtorOrigin::Synthesised(_)))
        {
            continue;
        }
        if !ctor.may_be_spliced_into_call_site() {
            continue;
        }
        if !ctor_is_inlinable(ctor, class, fields, self_param, &has_dtor) {
            continue;
        }
        out.insert(
            ctor.id,
            EligibleCtor {
                throws: match ctor.throws.is_empty() {
                    true => CtorThrows::Never,
                    false => CtorThrows::Declared,
                },
                self_param,
                value_param_count: ctor.params.len().saturating_sub(1),
                float_mode: ctor.carried_float_mode(),
                body: ctor_body_as_statements(ctor),
            },
        );
    }
    out
}

/// The field list of a base-less, non-generic class or exception, or
/// `None` for anything else (a base chain / template / struct / enum is
/// out of scope for the first cut).
fn base_less_class_fields(def: &HirTypeDef) -> Option<&[axle_hir::program::HirField]> {
    match def {
        HirTypeDef::Class {
            fields,
            base: None,
            type_params,
            ..
        } => type_params.is_empty().then_some(fields.as_slice()),
        HirTypeDef::Exception {
            fields, base: None, ..
        } => Some(fields),
        HirTypeDef::Class { .. }
        | HirTypeDef::Exception { .. }
        | HirTypeDef::Struct { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Alias { .. } => None,
    }
}

/// `true` when `ctor`'s body is a straight line of `self.field = rhs`,
/// one per field, covering every field, with every owned-heap field
/// initialised by a `new LeafChild(pure args)` and every POD field by a
/// pure leaf.
///
/// The last init is commonly the block's tail expression (an `Assign` whose
/// unit value the void ctor discards) rather than a statement — both count.
fn ctor_is_inlinable(
    ctor: &HirFunction,
    class: TypeId,
    fields: &[axle_hir::program::HirField],
    self_param: ParamId,
    has_dtor: &HashSet<TypeId>,
) -> bool {
    if fields.is_empty() {
        return false;
    }
    // Collect the field inits: every statement must be one, and the
    // optional tail expression (a void ctor's discarded `self.f = …`
    // value) must be one too when present.
    let mut inits: Vec<(FieldIndex, &HirExpr)> = Vec::with_capacity(fields.len());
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
        let idx = index.index();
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
fn stmt_field_init(
    stmt: &HirStmt,
    class: TypeId,
    self_param: ParamId,
) -> Option<(FieldIndex, &HirExpr)> {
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
) -> Option<(FieldIndex, &HirExpr)> {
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
    match field_ty.owned_object_class() {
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

/// Phase C — the splicing walk. Overriding `visit_block` (rather than
/// hand-rolling a statement walk) keeps the descent on the exhaustive
/// [`HirVisitMut`] machinery, so a new block-bearing statement kind is
/// covered automatically.
struct Splicer<'a> {
    eligible: &'a HashMap<FunctionId, EligibleCtor>,
    /// The allocations that escape, which a raising constructor's container must
    /// not be among.
    escaping: &'a HashSet<HirNodeId>,
    /// The float mode of the function being walked.
    caller_mode: FpMode,
    ids: &'a mut NodeIdAllocator,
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
    /// Whether a raising constructor stays a call at the allocation `site`: its
    /// container escapes, or no verdict can be filed against its id.
    fn keeps_the_call(&self, site: HirNodeId) -> bool {
        !site.names_one_node() || self.escaping.contains(&site)
    }

    /// If `stmt` is `let p = new C(pure args)` for an eligible class `C`,
    /// empty the allocation's args, stamp the site, and return the
    /// substituted ctor body to splice after the decl. Else `None`.
    fn try_splice(&mut self, stmt: &mut HirStmt) -> Option<Vec<HirStmt>> {
        let HirStmtKind::VariableDecl(decl) = &mut stmt.kind else {
            return None;
        };
        let container = decl.local;
        let init = decl.init.as_mut()?;
        let site_id = init.id;
        let alloc = match &mut init.kind {
            HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => a,
            _ => return None,
        };

        // Snapshot the ctor plan, dropping the `self.eligible` borrow
        // before `self.ids` is used by substitution. The site runs the
        // constructor sema resolved and stamped on it — a class may declare
        // several, so the map is keyed by that `FunctionId`, not the class.
        let (self_param, float_mode, body) = {
            let ec = alloc.ctor_fid.and_then(|fid| self.eligible.get(&fid))?;
            if alloc.args.len() != ec.value_param_count {
                return None;
            }
            if ec.throws == CtorThrows::Declared && self.keeps_the_call(site_id) {
                return None;
            }
            (ec.self_param, ec.float_mode, ec.body.clone())
        };

        let site = OpenedSite {
            pass: "ctor_inline",
            node: site_id,
            caller_mode: self.caller_mode,
        };
        if let Err(refusal) = site.admits(&alloc.args, float_mode) {
            refusal.file();
            return None;
        }
        let spliced = CtorSubst {
            self_param,
            container,
            args: &alloc.args,
        }
        .splice_body(&body, self.ids);
        alloc.args.clear();

        // The site's own record of what happened to its constructor. Written in
        // the same step as the splice, so an allocation whose body was inlined
        // cannot be found claiming it still owes the call.
        alloc.set_ctor(CtorDisposition::InlinedAtSite);
        Some(spliced)
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::verdict::{AccessBytes, InlineRequest};

    use axle_hir::expr::{HirAllocation, HirAssignExpr, HirExpr, HirLValue};
    use axle_hir::program::{HirField, HirParameter};
    use axle_hir::stmt::{HirBlock, HirStmt, HirVariableDecl};

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    /// Stamp `Pair`'s `ClassFacts::dtor` — the fact `compute_eligible`'s gate
    /// reads, standing in for what `synth_destructors` writes in a real pipeline.
    fn set_pair_dtor(p: &mut HirProgram, origin: DtorOrigin) {
        p.types_def_mut(TypeId::new(1))
            .and_then(|d| d.class_facts_mut())
            .expect("Pair carries facts")
            .set_dtor(origin);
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
            index: FieldIndex::new(index),
            origin: pair,
            bytes: AccessBytes::default(),
        };
        let value = expr(
            200 + index,
            HirType::heap_owned_class(wrap),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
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
    /// `let p = new Pair(1, 2)`. `Pair`'s `ClassFacts::dtor` marks it a
    /// synthesised-dtor container — the fact the gate reads.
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
                // The site resolves Pair's constructor — `FunctionId(0)`, the
                // one this fixture pushes.
                ctor_fid: Some(FunctionId::new(0)),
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
        set_pair_dtor(&mut p, DtorOrigin::Synthesised(FunctionId::new(0)));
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
        assert_eq!(
            a.ctor,
            CtorDisposition::InlinedAtSite,
            "the site carries its own record, which codegen reads to skip the ctor call"
        );
        // Each spliced statement writes a field with an arena-promotable child.
        for s in &stmts[1..] {
            assert!(
                matches!(&s.kind, HirStmtKind::Expression(e) if matches!(e.kind, HirExprKind::Assign(_))),
                "spliced statements are field-init assignments"
            );
        }
    }

    /// The disposition separates the container from its children: the one
    /// spliced carries `InlinedAtSite`, the two written by the spliced body are
    /// ordinary allocations. A writer that stamped every allocation it visited
    /// would fail here, and so would one that stamped none.
    #[test]
    fn test_run_stamps_only_the_spliced_container() {
        let mut p = make_program();
        run(&mut p);
        let seen = alloc_dispositions(&p);
        assert_eq!(
            seen.len(),
            3,
            "the container and its two spliced children are all visited"
        );
        let stamped: Vec<HirNodeId> = seen
            .iter()
            .filter(|(_, ctor)| *ctor == CtorDisposition::InlinedAtSite)
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(stamped.len(), 1, "exactly the container is stamped");
        assert_eq!(
            stamped[0], seen[0].0,
            "the container is the declaration's own allocation"
        );
    }

    /// A constructor kept out of line (`HirFunction::is_kept_out_of_line`: an
    /// `@inline(never)` request, a cold split) keeps its call: the splice reads
    /// the same door as every other inliner. The source refuses an annotation
    /// on a constructor, so the request is set on the HIR.
    #[test]
    fn test_run_constructor_kept_out_of_line_is_not_spliced() {
        let mut p = make_program();
        p.functions[0].inline_request = InlineRequest::Never;
        run(&mut p);
        assert_eq!(
            caller_stmts(&p).len(),
            1,
            "no body is spliced after the decl"
        );
        for (_, ctor) in alloc_dispositions(&p) {
            assert_eq!(ctor, CtorDisposition::Invoked);
        }
    }

    /// A site the gate refuses keeps the default that emits the call — the
    /// direction that constructs every object exactly once. A disposition
    /// written on a refused site would run the constructor over an object no
    /// splice ever built.
    #[test]
    fn test_run_refused_site_keeps_the_invoking_default() {
        let mut p = make_program();
        set_pair_dtor(&mut p, DtorOrigin::None);
        run(&mut p);
        assert!(
            !alloc_dispositions(&p).is_empty(),
            "the walk still visits the allocations a stamping writer would have marked"
        );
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
        set_pair_dtor(&mut p, DtorOrigin::UserWritten(FunctionId::new(0)));
        run(&mut p);
        let stmts = caller_stmts(&p);
        assert_eq!(
            stmts.len(),
            1,
            "no splice for a container whose destructor is not synthesised"
        );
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
        assert_eq!(a.ctor, CtorDisposition::Invoked, "no site stamped");
    }

    /// The `HirNodeId(0)` placeholder shares its id with every other
    /// synthesised node, so a site recorded *under an id* would have to be
    /// refused here: the key would name this allocation and reach all of them.
    /// The disposition rides the node, so a shared id is no reason to decline
    /// the inline.
    #[test]
    fn test_run_zero_id_alloc_site_is_inlined_like_any_other() {
        let mut p = make_program();
        // Force the caller's Pair allocation node to the shared placeholder.
        let HirStmtKind::VariableDecl(d) = &mut p.functions[1].body.stmts[0].kind else {
            unreachable!("caller's first stmt is the decl");
        };
        d.init.as_mut().expect("decl keeps its init").id = HirNodeId::new(0);
        run(&mut p);
        let stmts = caller_stmts(&p);
        assert_eq!(stmts.len(), 3, "the ctor body is spliced as usual");
        let HirStmtKind::VariableDecl(d) = &stmts[0].kind else {
            unreachable!("decl untouched");
        };
        let init = d.init.as_ref().expect("decl keeps its init");
        let HirExprKind::HeapAlloc(a) = &init.kind else {
            unreachable!("Pair alloc node unchanged");
        };
        assert_eq!(a.ctor, CtorDisposition::InlinedAtSite);
        assert!(a.args.is_empty(), "ctor args are emptied on inline");
    }

    /// The source the full-pipeline constructor tests share. `Pair` owns two
    /// `Wrap` leaves and a count; `COUNT_INIT` is the one field init a case
    /// varies, `MAIN_BODY` the caller's body.
    const PAIR_TEMPLATE: &str = "
fn twice(x : i32) : i32 { let y : i32 = x * 2; return y; }
class Wrap {
    pub(file) v : i32;
    Wrap(v : i32) { self.v = v; }
}
class Pair {
    pub(file) a : Wrap;
    pub(file) b : Wrap;
    pub(file) n : i32;
    Pair(x : i32, y : i32) {
        self.a = new Wrap(x);
        self.b = new Wrap(y);
        self.n = COUNT_INIT;
    }
}
fn main() : i32 {
    MAIN_BODY
}
";

    fn pair_program(count_init: &str, main_body: &str) -> HirProgram {
        let source = PAIR_TEMPLATE
            .replace("COUNT_INIT", count_init)
            .replace("MAIN_BODY", main_body);
        crate::tests::analyze_code(&source).expect("the fixture compiles")
    }

    /// The allocation the first `let` of `function` binds, when it allocates.
    fn first_let_alloc<'p>(program: &'p HirProgram, function: &str) -> Option<&'p HirAllocation> {
        let f = crate::tests::user_fn(program, function);
        f.body.stmts.iter().find_map(|s| match &s.kind {
            HirStmtKind::VariableDecl(d) => match d.init.as_ref().map(|e| &e.kind) {
                Some(HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a)) => Some(a),
                _ => None,
            },
            _ => None,
        })
    }

    /// The positive twin of the declines below: a straight-line constructor
    /// whose arguments are pure leaves and whose children are leaves is spliced.
    #[test]
    fn test_pipeline_pair_with_pure_arguments_is_inlined_at_its_site() {
        let program = pair_program("y + 1", "let p : Pair = new Pair(1, 2); return p.n;");
        let a = first_let_alloc(&program, "main").expect("main binds an allocation");
        assert_eq!(
            a.ctor,
            CtorDisposition::InlinedAtSite,
            "the straight-line constructor is spliced"
        );
        assert!(a.args.is_empty(), "the spliced site drops its arguments");
    }

    /// A call among the arguments would be evaluated once per parameter read,
    /// so the site keeps its constructor call.
    #[test]
    fn test_pipeline_pair_with_call_argument_keeps_the_constructor_call() {
        let program = pair_program("y + 1", "let p : Pair = new Pair(twice(1), 2); return p.n;");
        let a = first_let_alloc(&program, "main").expect("main binds an allocation");
        assert_eq!(a.ctor, CtorDisposition::Invoked, "the call is not spliced");
        assert_eq!(a.args.len(), 2, "the arguments stay on the call");
    }

    /// The source the raising-constructor tests share: `Pair`'s constructor is the
    /// straight line of leaf stores the splice accepts, and `Leaf`'s raises.
    /// `BUILD_BODY` is the one thing a case varies.
    const RAISING_PAIR_TEMPLATE: &str = "
exception Boom extends RuntimeException {
    Boom(m : string) { super(m); }
}
class Leaf {
    pub(file) v : i32;
    Leaf(v : i32) ! Boom {
        self.v = v;
        if (v < 0) { throw Boom(\"negative\"); }
    }
}
class Pair {
    pub(file) a : Leaf;
    pub(file) b : Leaf;
    Pair(x : i32, y : i32) ! Boom {
        self.a = new Leaf(x);
        self.b = new Leaf(y);
    }
}
BUILD_FN
fn main() : i32 {
    try { return build(1, 2); } catch e : Boom { return 2; }
}
";

    /// The disposition of the allocation the first `let` of `function` binds.
    fn first_let_disposition(program: &HirProgram, function: &str) -> Option<CtorDisposition> {
        let f = crate::tests::user_fn(program, function);
        f.body.stmts.iter().find_map(|s| match &s.kind {
            HirStmtKind::VariableDecl(d) => d.init.as_ref()?.alloc_ctor_disposition(),
            _ => None,
        })
    }

    /// A raising constructor building a container its function never lets out.
    const CONFINED_BUILD: &str = "fn build(x : i32, y : i32) : i32 ! Boom {
    let p : Pair = new Pair(x, y);
    return p.a.v + p.b.v;
}";

    /// A constructor that declares what it throws is spliced into a container
    /// nothing outlives: the container is a named local, so its scope release and
    /// the unwind edge free what the stores wrote, and the promotions keep the
    /// stack and arena placement the splice exists for.
    #[test]
    fn test_pipeline_throwing_constructor_of_a_confined_container_is_inlined() {
        let source = RAISING_PAIR_TEMPLATE.replace("BUILD_FN", CONFINED_BUILD);
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        assert_eq!(
            first_let_disposition(&program, "build"),
            Some(CtorDisposition::InlinedAtSite),
            "the confined container takes its constructor's body"
        );
    }

    /// The promotion the splice buys survives a raising constructor: the
    /// container and both children leave the heap, so the function allocates
    /// nothing with `malloc`.
    #[test]
    fn test_pipeline_raising_ctor_of_a_confined_container_keeps_children_off_heap() {
        use axle_hir::visitor::{walk_hir_expr, HirVisit};
        struct HeapAllocations {
            count: usize,
        }
        impl HirVisit for HeapAllocations {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if matches!(expr.kind, HirExprKind::HeapAlloc(_)) {
                    self.count += 1;
                }
                walk_hir_expr(self, expr);
            }
        }
        let source = RAISING_PAIR_TEMPLATE.replace("BUILD_FN", CONFINED_BUILD);
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let mut heap = HeapAllocations { count: 0 };
        heap.visit_block(&crate::tests::user_fn(&program, "build").body);
        assert_eq!(heap.count, 0, "the container and its children are promoted");
    }

    /// A container that is returned has no scope release, so a splice would leak
    /// its block and the children stored before a later one raises: the call is
    /// kept, because it frees what it built and the block it abandoned.
    #[test]
    fn test_pipeline_throwing_constructor_of_an_escaping_container_keeps_the_call() {
        let source = RAISING_PAIR_TEMPLATE.replace(
            "BUILD_FN",
            "fn make(x : i32, y : i32) : Pair ! Boom {
    let p : Pair = new Pair(x, y);
    return p;
}
fn build(x : i32, y : i32) : i32 ! Boom {
    let p : Pair = make(x, y);
    return p.a.v;
}",
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        assert_eq!(
            first_let_disposition(&program, "make"),
            Some(CtorDisposition::Invoked),
            "an escaping container keeps the constructor call"
        );
        let f = crate::tests::user_fn(&program, "make");
        let HirStmtKind::VariableDecl(d) = &f.body.stmts[0].kind else {
            panic!("make binds its container first");
        };
        let init = d.init.as_ref().expect("the declaration keeps its init");
        let HirExprKind::HeapAlloc(a) = &init.kind else {
            panic!("an escaping container stays a heap allocation");
        };
        assert_eq!(a.args.len(), 2, "the arguments stay on the call");
    }

    /// A `Wrap` that owns a `Leaf` has a destructor, so a `Pair` that stores
    /// one would release a child its splice never frees: the site is refused.
    #[test]
    fn test_pipeline_child_with_a_destructor_refuses_the_container_splice() {
        let source = "
class Leaf {
    pub(file) v : i32;
    Leaf(v : i32) { self.v = v; }
}
class Wrap {
    pub(file) inner : Leaf;
    Wrap(v : i32) { self.inner = new Leaf(v); }
}
class Pair {
    pub(file) a : Wrap;
    pub(file) b : Wrap;
    Pair(x : i32, y : i32) {
        self.a = new Wrap(x);
        self.b = new Wrap(y);
    }
}
fn main() : i32 {
    let _p : Pair = new Pair(1, 2);
    return 0;
}
";
        let program = crate::tests::analyze_code(source).expect("the fixture compiles");
        let a = first_let_alloc(&program, "main").expect("main binds an allocation");
        assert_eq!(a.ctor, CtorDisposition::Invoked, "the child owns a release");
    }

    /// A POD field initialised by a call is not a pure leaf, so the
    /// constructor is not a straight line of leaf stores and is not spliced.
    #[test]
    fn test_pipeline_pod_field_initialised_by_a_call_keeps_the_constructor_call() {
        let program = pair_program("twice(y)", "let p : Pair = new Pair(1, 2); return p.n;");
        let a = first_let_alloc(&program, "main").expect("main binds an allocation");
        assert_eq!(a.ctor, CtorDisposition::Invoked, "the count is not a leaf");
    }

    /// The same constructor with its count initialised by a pure leaf is the
    /// positive twin of the decline above.
    #[test]
    fn test_pipeline_pod_field_initialised_by_a_leaf_is_inlined() {
        let program = pair_program("y + 1", "let p : Pair = new Pair(1, 2); return p.n;");
        let a = first_let_alloc(&program, "main").expect("main binds an allocation");
        assert_eq!(a.ctor, CtorDisposition::InlinedAtSite);
    }

    /// A second run over an already-spliced site finds its arguments empty and
    /// splices nothing: the statement count after the pipeline's own run and
    /// after this one agree.
    #[test]
    fn test_run_second_pass_over_a_spliced_site_adds_no_statements() {
        let mut program = pair_program("y + 1", "let p : Pair = new Pair(1, 2); return p.n;");
        let before = crate::tests::user_fn(&program, "main").body.stmts.len();
        run(&mut program);
        let after = crate::tests::user_fn(&program, "main").body.stmts.len();
        assert_eq!(before, after, "the constructor body is not spliced twice");
    }

    /// A constructor body with a `let` between its field stores is not a
    /// straight line of field inits, and the splice would drop that binding.
    #[test]
    fn test_pipeline_constructor_with_a_let_between_its_stores_keeps_the_call() {
        let source = "
class Wrap {
    pub(file) v : i32;
    Wrap(v : i32) { self.v = v; }
}
class Pair {
    pub(file) a : Wrap;
    pub(file) b : Wrap;
    Pair(x : i32, y : i32) {
        self.a = new Wrap(x);
        let t : i32 = y;
        self.b = new Wrap(t);
    }
}
fn main() : i32 {
    let p : Pair = new Pair(1, 2);
    return p.a.v;
}
";
        let program = crate::tests::analyze_code(source).expect("the fixture compiles");
        let a = first_let_alloc(&program, "main").expect("main binds an allocation");
        assert_eq!(
            a.ctor,
            CtorDisposition::Invoked,
            "a let is not a field init"
        );
    }
}
