//! Grafting trait default method bodies onto an implementing class.
//!
//! A `trait` method may carry a default body. A class that implements the
//! trait but omits the method should inherit that body. The contract (the
//! method signatures) lowers to `HirTypeDef::Trait`, but the default *body*
//! stays on the AST `TraitDecl` — it can only be lowered against a concrete
//! implementing class (its `self.<method>()` / `self.<field>` references
//! resolve there). So for each implementing class that omits a defaulted
//! method, a free `HirFunction` (leading `self : HeapOwned<User(class)>`) is
//! recorded in `HirProgram::trait_default_impls`. Method-call resolution
//! reads that table as a fallback (`HirCallTarget::Function`), and
//! `hir_analyses::trait_dispatch_rows` fills the same body into the class's
//! dispatch row so a call through a trait-typed receiver dispatches to it.
//! Codegen needs no change (CONV-001).
//!
//! The work is split across two passes so a call lowered **before** the
//! class is declared still resolves:
//! - pass 1 ([`preregister_ids`]) reserves the `FunctionId` and records the
//!   `trait_default_impls` entry — the *decision* of which methods to graft,
//!   taken from the AST ([`defaulted_grafts`]) so it needs no class HIR;
//! - pass 3 ([`fill_trait_default_bodies`], from `lower_decls::on_class`)
//!   lowers each reserved entry's body, once the class's members exist.
//!
//! A trait comes from one of three places, read through one [`TraitScope`] so
//! pass 1 and pass 3 cannot disagree:
//! - the unit itself — the body is lowered as written;
//! - a **dependency crate** — its declaration is kept in the export table and the
//!   body is lowered by [`DependencyGraft`] against the trait's resolved
//!   contract; a body the implementing crate would read differently is refused
//!   with a typed error at the implementer, never dropped;
//! - a **stdlib trait** — the body travels in the metadata
//!   (`HirTraitMethodExport::default_body`) and is reconstructed
//!   ([`reserve_metadata_grafts`] / [`fill_metadata_default`]), but only for the
//!   self-referential primitive bodies the build admits
//!   (`default_body_graftable`); richer ones need a shared id remapper.

use std::collections::{HashMap, HashSet};

use axle_ast::declaration::{ClassDecl, ClassMember, TraitDecl};
use axle_diagnostics::Span;
use axle_hir::{
    naming, visitor, FunctionId, HirExpr, HirFunction, HirFunctionKind, HirType, HirVisitMut,
    NodeIdAllocator, TraitDefaultImpl, TypeId,
};

use super::trait_default_carry::DependencyGraft;
use super::trait_source::{TraitScope, VisibleTrait};
use super::{as_named, supertypes};
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function::{self, DefaultReceiver};

/// Reserve a `FunctionId` and record a `trait_default_impls` entry for every
/// defaulted trait method `c` omits. Called from pass 1 (`preregister_ids`):
/// reserving the id and the dispatch entry up front makes the graft visible
/// to a call site lowered before the class is declared, so
/// `try_trait_default_method` resolves it instead of raising `E0015`. The
/// placeholder body is overwritten in pass 3 by [`fill_trait_default_bodies`].
pub(in crate::hir_builder) fn reserve_trait_default_grafts(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    classes: &HashMap<&str, &ClassDecl>,
    span: Span,
) {
    // Collect the names up front so the borrow of the context is released
    // before the placeholder pushes below.
    let scope = TraitScope {
        local: traits,
        ctx: &*ctx,
    };
    let methods = defaulted_grafts(c, &scope, classes);
    for method_name in methods {
        let placeholder = HirFunction::placeholder(naming::qualify(&c.name, &method_name), span);
        let function = ctx.program.push_function(placeholder);
        ctx.program.trait_default_impls.push(TraitDefaultImpl {
            class_id,
            method_name,
            function,
        });
    }
    reserve_metadata_grafts(ctx, c, class_id, traits, classes, span);
}

/// Reserve a graft for every defaulted method a **stdlib trait** the class
/// implements carries a body for and the class omits. The metadata mirror of
/// the AST reservation above, deduped against grafts already recorded.
fn reserve_metadata_grafts(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    classes: &HashMap<&str, &ClassDecl>,
    span: Span,
) {
    let scope = TraitScope {
        local: traits,
        ctx: &*ctx,
    };
    let names = metadata_default_method_names(c, &scope, classes);
    for method_name in names {
        let already = ctx
            .program
            .trait_default_impls
            .iter()
            .any(|d| d.class_id == class_id && d.method_name == method_name);
        if already {
            continue;
        }
        let placeholder = HirFunction::placeholder(naming::qualify(&c.name, &method_name), span);
        let function = ctx.program.push_function(placeholder);
        ctx.program.trait_default_impls.push(TraitDefaultImpl {
            class_id,
            method_name,
            function,
        });
    }
}

/// Names of the defaulted methods the class omits across every stdlib trait
/// it implements (trait plus transitive `extends`). A name the scope already
/// resolves — a trait of this unit or of a dependency crate — is skipped: that
/// trait grafts via the AST path.
fn metadata_default_method_names(
    c: &ClassDecl,
    scope: &TraitScope<'_, '_>,
    classes: &HashMap<&str, &ClassDecl>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = c
        .traits
        .iter()
        .filter_map(|t| as_named(t).map(str::to_string))
        .collect();
    while let Some(name) = stack.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        if scope.node_named(&name).is_some() {
            continue; // an AST trait grafts via the AST path
        }
        let Some((_, export)) = scope.ctx.stdlib_meta.find_trait_any_module(&name) else {
            continue;
        };
        for m in &export.methods {
            if m.default_body.is_none() {
                continue;
            }
            if ast_class_provides_method(c, classes, &m.name) {
                continue;
            }
            if seen.insert(m.name.clone()) {
                out.push(m.name.clone());
            }
        }
        for parent in &export.extends {
            stack.push(parent.clone());
        }
    }
    out
}

/// The names of the defaulted trait methods class `c` omits, deduped — the set
/// to graft. Decided purely from the AST (the scope for default bodies, the
/// class map for the base chain), so pass 1 can reserve a `FunctionId` for
/// each before any class HIR exists. A method the class provides (own member
/// or inherited from a base class) is left out: the class body wins.
fn defaulted_grafts(
    c: &ClassDecl,
    scope: &TraitScope<'_, '_>,
    classes: &HashMap<&str, &ClassDecl>,
) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for visible in supertypes::class_traits(c, scope) {
        for m in &visible.decl().methods {
            if m.default_body.is_none() {
                continue;
            }
            if ast_class_provides_method(c, classes, &m.name) {
                continue;
            }
            // Reachable through several supertraits — graft only once.
            if seen.insert(m.name.clone()) {
                out.push(m.name.clone());
            }
        }
    }
    out
}

/// Fill the body of every trait-default graft pass 1 reserved for `class_id`.
/// Each `trait_default_impls` entry for the class names a method whose default
/// body lives on one of the implemented traits' AST; lower it into the
/// reserved `FunctionId`. Runs in pass 3 after the class's own members are
/// lowered, so the body's `self.<member>` references resolve.
pub(in crate::hir_builder) fn fill_trait_default_bodies(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    span: Span,
) {
    // Snapshot the reserved `(fid, method)` pairs so the immutable borrow of
    // `trait_default_impls` is released before the mutable `convert` calls.
    let pending: Vec<(FunctionId, String)> = ctx
        .program
        .trait_default_impls
        .iter()
        .filter(|d| d.class_id == class_id)
        .map(|d| (d.function, d.method_name.clone()))
        .collect();
    if pending.is_empty() {
        return;
    }
    let scope = TraitScope {
        local: traits,
        ctx: &*ctx,
    };
    let impl_traits = supertypes::class_traits(c, &scope);
    for (fid, method_name) in pending {
        let ast_method = impl_traits
            .iter()
            .find_map(|visible| Some((visible, visible.defaulted_method(&method_name)?)));
        match ast_method {
            Some((visible, m)) => {
                let Some(default_body) = &m.default_body else {
                    continue;
                };
                let lowered = match visible {
                    VisibleTrait::Local(_) => {
                        let key = naming::qualify(&c.name, &m.name);
                        Some(function::convert_default_method(
                            ctx,
                            &key,
                            class_id,
                            m,
                            default_body,
                            span,
                        ))
                    }
                    VisibleTrait::Dependency { id, .. } => DependencyGraft {
                        owner_name: &c.name,
                        owner: class_id,
                        receiver: DefaultReceiver::Pointer,
                        trait_id: *id,
                        method: m,
                    }
                    .lower(ctx, span),
                };
                if let Some(hir_fn) = lowered {
                    ctx.program.set_function(fid, hir_fn);
                }
            }
            // No AST default — the reserved graft came from a stdlib trait;
            // reconstruct the carried metadata body.
            None => fill_metadata_default(ctx, c, class_id, &method_name, fid),
        }
    }
}

/// Fill a graft reserved by [`reserve_metadata_grafts`] from the carried
/// metadata default body. A miss (carry-only state) leaves the reserved
/// placeholder's empty body — conformance already accepted the omission.
fn fill_metadata_default(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    method_name: &str,
    fid: FunctionId,
) {
    if let Some(reconstructed) = reconstruct_metadata_default(ctx, c, class_id, method_name) {
        ctx.program.set_function(fid, reconstructed);
    }
}

/// Reconstruct the carried default body of `method_name` onto the user class
/// `class_id`: its build-time `self` slot names the stdlib implementing class,
/// so map that id onto `class_id`; the build-guarded primitive body then needs
/// only a fresh-node-id walk (bounded cousin of `stdlib_class::generic_template`).
fn reconstruct_metadata_default(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    method_name: &str,
) -> Option<HirFunction> {
    let mut f = find_metadata_default_export(ctx, c, method_name)?;
    let mut type_map: HashMap<TypeId, TypeId> = HashMap::new();
    if let Some(sid) = f.params.first().and_then(|p| peel_user_id(&p.ty)) {
        type_map.insert(sid, class_id);
    }
    // Signature annotations the body walk does not reach.
    for p in &mut f.params {
        p.ty = remap_type(&p.ty, &type_map);
    }
    f.return_type = remap_type(&f.return_type, &type_map);
    f.throws = f.throws.iter().map(|t| remap_type(t, &type_map)).collect();
    for l in &mut f.locals {
        l.ty = remap_type(&l.ty, &type_map);
    }
    // Fresh node ids + node-type re-map, publishing the high-water mark back.
    ctx.with_node_ids(|ids| {
        MetaBodyRemap {
            type_map: &type_map,
            ids,
        }
        .visit_block(&mut f.body);
    });
    // Rebind onto the user class; `carried_body` keeps later transforms from
    // re-inserting the already-lowered body's cleanup (double-free).
    let self_param = match &f.kind {
        HirFunctionKind::Method { self_param, .. } => Some(*self_param),
        _ => None,
    };
    if let Some(self_param) = self_param {
        f.kind = HirFunctionKind::Method {
            class: class_id,
            self_param,
        };
    }
    f.name = naming::qualify(&c.name, method_name);
    f.carried_body = true;
    Some(f)
}

/// The carried default body for `method_name` among the stdlib traits the
/// class implements (trait plus transitive `extends`); cloned to drop the borrow.
fn find_metadata_default_export(
    ctx: &LowerCtx,
    c: &ClassDecl,
    method_name: &str,
) -> Option<HirFunction> {
    let mut visited: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = c
        .traits
        .iter()
        .filter_map(|t| as_named(t).map(str::to_string))
        .collect();
    while let Some(name) = stack.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        let Some((_, export)) = ctx.stdlib_meta.find_trait_any_module(&name) else {
            continue;
        };
        if let Some(body) = export
            .methods
            .iter()
            .find(|m| m.name == method_name)
            .and_then(|m| m.default_body.as_ref())
        {
            return Some(body.clone());
        }
        for parent in &export.extends {
            stack.push(parent.clone());
        }
    }
    None
}

/// Recover the `User(TypeId)` under the carried `self` slot's wrappers.
fn peel_user_id(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::User(id) => Some(*id),
        HirType::HeapOwned(i)
        | HirType::HeapShared(i)
        | HirType::HeapWeak(i)
        | HirType::Borrow(i)
        | HirType::Nullable(i) => peel_user_id(i),
        HirType::ArenaRef(i, _) => peel_user_id(i),
        _ => None,
    }
}

/// Rebuild a type with every `User(stdlib_id)` translated through `map`
/// (identity for an unmapped id). Only the wrappers the carried `self` slot
/// can wear are rebuilt — the sole place the stdlib-class id appears in a
/// build-guarded default's signature; any other shape falls through unchanged.
fn remap_type(ty: &HirType, map: &HashMap<TypeId, TypeId>) -> HirType {
    let m = |id: TypeId| map.get(&id).copied().unwrap_or(id);
    match ty {
        HirType::User(id) => HirType::User(m(*id)),
        HirType::HeapOwned(i) => HirType::HeapOwned(Box::new(remap_type(i, map))),
        HirType::HeapShared(i) => HirType::HeapShared(Box::new(remap_type(i, map))),
        HirType::HeapWeak(i) => HirType::HeapWeak(Box::new(remap_type(i, map))),
        HirType::Borrow(i) => HirType::Borrow(Box::new(remap_type(i, map))),
        HirType::Nullable(i) => HirType::Nullable(Box::new(remap_type(i, map))),
        HirType::ArenaRef(i, r) => HirType::ArenaRef(Box::new(remap_type(i, map)), *r),
        other => other.clone(),
    }
}

/// `HirVisitMut` re-allocating each expression's node id and re-mapping its
/// type — enough for the build-guarded primitive default body.
struct MetaBodyRemap<'a> {
    type_map: &'a HashMap<TypeId, TypeId>,
    ids: &'a mut NodeIdAllocator,
}

impl HirVisitMut for MetaBodyRemap<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        expr.id = self.ids.fresh();
        expr.ty = remap_type(&expr.ty, self.type_map);
        visitor::walk_hir_expr_mut(self, expr);
    }
}

/// Whether class `c` (or any class in its AST base chain) declares a method
/// named `method` as a real member — i.e. provides its own body, which wins
/// over a trait default. A `base` that is not a user class in this unit (a
/// stdlib-synthesised base, absent from `classes`) ends the walk; its native
/// methods carry no dotted name and never satisfy the trait contract by
/// simple name anyway, so the conformance pass already treats them as absent.
fn ast_class_provides_method(
    c: &ClassDecl,
    classes: &HashMap<&str, &ClassDecl>,
    method: &str,
) -> bool {
    let mut current = Some(c);
    let mut seen: HashSet<&str> = HashSet::new();
    while let Some(cd) = current {
        if !seen.insert(cd.name.as_str()) {
            break;
        }
        let declares = cd
            .members
            .iter()
            .any(|m| matches!(m, ClassMember::Method(meth) if meth.name == method));
        if declares {
            return true;
        }
        current = cd
            .base_class
            .as_ref()
            .and_then(as_named)
            .and_then(|name| classes.get(name).copied());
    }
    false
}

#[cfg(test)]
mod tests {
    use axle_hir::{HirExprKind, HirFunctionKind, HirStmtKind, HirTypeDef, TraitDefaultImpl};

    use crate::tests::analyze_code;

    /// Find the `TypeId` of the class named `name` in the lowered program.
    fn class_id(hir: &axle_hir::HirProgram, name: &str) -> axle_hir::TypeId {
        hir.types
            .iter()
            .find_map(|(id, def)| match def {
                HirTypeDef::Class { name: n, .. } if n == name => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("class `{name}` not found in lowered program"))
    }

    /// The `trait_default_impls` entries grafted onto `class_id`.
    fn grafts_for(
        hir: &axle_hir::HirProgram,
        class_id: axle_hir::TypeId,
    ) -> Vec<&TraitDefaultImpl> {
        hir.trait_default_impls
            .iter()
            .filter(|d| d.class_id == class_id)
            .collect()
    }

    /// A class that omits a defaulted trait method earns a graft: the
    /// `trait_default_impls` entry names the right method, and the lowered
    /// body is a real filled-in method (not the pass-1 empty placeholder —
    /// `HirFunction::placeholder` leaves `body.result` at `None`).
    #[test]
    fn test_trait_default_graft_created_when_method_omitted() {
        let src = "\
trait Area {\n\
    fn base(self) : i32;\n\
    fn describe(self) : i32 { return self.base() + 1; }\n\
}\n\
class Shape : Area {\n\
    constructor() {}\n\
    fn base(self) : i32 { return 5; }\n\
}\n\
fn use_it(s : Shape) : i32 { return s.describe(); }\n\
";
        let hir = analyze_code(src).expect("graft-eligible program compiles");
        let shape = class_id(&hir, "Shape");
        let grafts = grafts_for(&hir, shape);
        assert_eq!(
            grafts.len(),
            1,
            "expected exactly one graft, got {grafts:?}"
        );
        assert_eq!(grafts[0].method_name, "describe");
        let grafted_fn = hir.function(grafts[0].function);
        assert!(
            matches!(grafted_fn.kind, HirFunctionKind::Method { .. }),
            "the graft must be rebound onto the class as a Method, got {:?}",
            grafted_fn.kind
        );
        assert!(
            grafted_fn.body.result.is_some() || !grafted_fn.body.stmts.is_empty(),
            "the graft must carry the lowered default body, not an empty placeholder"
        );
    }

    /// A class that overrides the defaulted method with its own body earns
    /// no graft — the class body wins over the trait default (own member
    /// checked before the default is considered).
    #[test]
    fn test_trait_default_no_graft_when_class_overrides() {
        let src = "\
trait Area {\n\
    fn base(self) : i32;\n\
    fn describe(self) : i32 { return self.base() + 1; }\n\
}\n\
class Shape : Area {\n\
    constructor() {}\n\
    fn base(self) : i32 { return 5; }\n\
    fn describe(self) : i32 { return 100; }\n\
}\n\
";
        let hir = analyze_code(src).expect("overriding program compiles");
        let shape = class_id(&hir, "Shape");
        assert!(
            grafts_for(&hir, shape).is_empty(),
            "an overriding class must not earn a graft"
        );
    }

    /// KNOWN GAP, reported rather than silently patched:
    /// `ast_class_provides_method`'s doc claims a base class that
    /// declares the method makes the derived class's own graft redundant.
    /// That base-chain walk reads `ClassDecl.base_class` off the **AST**,
    /// but `parse_supertypes` (`axle_parser::declarations::structs`)
    /// always leaves it `None` for the unified `class C : Base, Trait`
    /// list — base vs. trait is classified later, only in HIR lowering
    /// (`class_inherit::lower_class_inheritance`, keyed on `class_type_ids`), and
    /// that classification is never written back onto the AST node. So for
    /// every ordinary class (the `exception` form is the one AST shape that
    /// does populate `base_class` directly), the walk's `current =
    /// cd.base_class...` step is dead: it can only ever inspect `cd`
    /// itself, never a real base. A class that implements a trait directly
    /// while its base already provides the method still earns a spurious
    /// graft here.
    ///
    /// This is not a miscompile: `resolve_type_method` /
    /// `trait_dispatch_rows::build_row` both resolve the *real* class method
    /// first and only fall back to `trait_default_impl_for` on a miss, so
    /// the inherited body is what every call site and vtable row actually
    /// dispatches to. The spurious graft is inert — reserved, lowered, and
    /// never read — but it is exactly the "extra `FunctionId` + extra
    /// lowered body for nothing" a compile-time-diet reader wouldn't
    /// expect. This test locks the CURRENT (surprising) behaviour so a fix
    /// to the base/trait classification shows up here as a test failure to
    /// update, not a silent behaviour change.
    #[test]
    fn test_trait_default_grafts_even_when_base_class_provides_method() {
        let src = "\
trait Area {\n\
    fn base(self) : i32;\n\
    fn describe(self) : i32 { return self.base() + 1; }\n\
}\n\
class Shape {\n\
    constructor() {}\n\
    fn describe(self) : i32 { return 999; }\n\
}\n\
class Circle : Shape, Area {\n\
    constructor() {}\n\
    fn base(self) : i32 { return 6; }\n\
}\n\
";
        let hir = analyze_code(src).expect("base-provides program compiles");
        let circle = class_id(&hir, "Circle");
        assert_eq!(
            grafts_for(&hir, circle).len(),
            1,
            "current behaviour: the base-chain skip in `ast_class_provides_method` \
             never engages for a `class C : Base, Trait` declaration, so `describe` \
             is (spuriously, but harmlessly) grafted onto Circle too"
        );
    }

    /// Two implemented traits declaring the *same* defaulted method name
    /// (a diamond) graft it exactly once — the `seen.insert` dedup in
    /// `defaulted_grafts` must not double-reserve the slot.
    #[test]
    fn test_trait_default_diamond_method_grafted_once() {
        let src = "\
trait A {\n\
    fn base(self) : i32;\n\
    fn describe(self) : i32 { return self.base() + 1; }\n\
}\n\
trait B {\n\
    fn base(self) : i32;\n\
    fn describe(self) : i32 { return self.base() + 2; }\n\
}\n\
class Combo : A, B {\n\
    constructor() {}\n\
    fn base(self) : i32 { return 1; }\n\
}\n\
";
        let hir = analyze_code(src).expect("diamond program compiles");
        let combo = class_id(&hir, "Combo");
        let grafts = grafts_for(&hir, combo);
        assert_eq!(
            grafts.len(),
            1,
            "a diamond-shaped default must graft exactly once, got {grafts:?}"
        );
        assert_eq!(grafts[0].method_name, "describe");
    }

    /// Two implemented traits declaring the *same* defaulted method name with
    /// *different* bodies: which body the graft carries is decided by the
    /// **order** [`supertypes::class_traits`] returns, and that order is a
    /// property of the walk — the LIFO stack visits the last-named supertype
    /// first — not of the set it visits. `fill_trait_default_bodies` takes the first
    /// trait in that order carrying a default, so `class Combo : A, B` runs
    /// B's body.
    ///
    /// The order is therefore observable in the compiled program, which is why
    /// the closure is not handed back as a set: a set-returning reachability
    /// engine would make this choice depend on hash iteration and the same
    /// source would call a different default from one build to the next. This
    /// test is the thing that goes red if that order is ever lost.
    #[test]
    fn test_trait_default_diamond_body_comes_from_the_last_named_trait() {
        let src = "trait A {
    fn describe(self) : i32 { return 100; }
}
trait B {
    fn describe(self) : i32 { return 200; }
}
class Combo : A, B {
    constructor() {}
}
";
        let hir = analyze_code(src).expect("diamond program compiles");
        let combo = class_id(&hir, "Combo");
        let grafts = grafts_for(&hir, combo);
        assert_eq!(grafts.len(), 1, "expected one graft, got {grafts:?}");
        let grafted_fn = hir.function(grafts[0].function);
        let literal = grafted_fn.body.stmts.iter().find_map(|st| match &st.kind {
            HirStmtKind::Return(Some(e)) => match e.kind {
                HirExprKind::IntLiteral(v) => Some(v),
                _ => None,
            },
            _ => None,
        });
        assert_eq!(
            literal,
            Some(200),
            "the last-named trait's default is the one grafted; got {:#?}",
            grafted_fn.body
        );
    }

    /// A default method declared on a *supertrait* (`trait Sub : Base`)
    /// still grafts onto a class that implements only `Sub` — the
    /// `supertypes::class_traits` walk must follow `supertraits` transitively.
    #[test]
    fn test_trait_default_grafted_through_supertrait() {
        let src = "\
trait Base {\n\
    fn x(self) : i32;\n\
    fn helper(self) : i32 { return self.x() + 10; }\n\
}\n\
trait Sub : Base {\n\
    fn y(self) : i32;\n\
}\n\
class Impl : Sub {\n\
    constructor() {}\n\
    fn x(self) : i32 { return 1; }\n\
    fn y(self) : i32 { return 2; }\n\
}\n\
";
        let hir = analyze_code(src).expect("supertrait program compiles");
        let impl_id = class_id(&hir, "Impl");
        let grafts = grafts_for(&hir, impl_id);
        assert_eq!(
            grafts.len(),
            1,
            "the supertrait's default must be reached transitively, got {grafts:?}"
        );
        assert_eq!(grafts[0].method_name, "helper");
    }

    /// A class implementing the **stdlib** trait `Rankable` (its default
    /// `rank()` body ships in the carried metadata, not the user's AST)
    /// and omitting `rank()` earns a graft through the metadata path
    /// ([`reserve_metadata_grafts`] / [`fill_metadata_default`]), exactly
    /// like [`test_trait_default_graft_created_when_method_omitted`] does
    /// for an AST trait. The reconstructed body is rebound onto the user
    /// class (`carried_body = true`, `kind` a `Method` on `Ranked`, not on
    /// the stdlib `DefaultRankable`) and carries the real default value
    /// (`return 0;`), not an empty placeholder.
    #[test]
    fn test_trait_default_metadata_graft_created_for_stdlib_trait_default() {
        let src = "\
class Ranked : Rankable {\n\
    constructor() {}\n\
}\n\
";
        let hir = analyze_code(src).expect("Rankable-implementing program compiles");
        let ranked = class_id(&hir, "Ranked");
        let grafts = grafts_for(&hir, ranked);
        assert_eq!(
            grafts.len(),
            1,
            "expected exactly one metadata graft, got {grafts:?}"
        );
        assert_eq!(grafts[0].method_name, "rank");
        let grafted_fn = hir.function(grafts[0].function);
        assert!(
            grafted_fn.carried_body,
            "a metadata-reconstructed default body must be marked `carried_body`"
        );
        match &grafted_fn.kind {
            HirFunctionKind::Method { class, .. } => {
                assert_eq!(
                    *class, ranked,
                    "the reconstructed body must be rebound onto the user class, not the \
                     stdlib carrier class"
                );
            }
            other => panic!("expected Method, got {other:?}"),
        }
        // The carried default is `return 0;` — a real body, not the
        // pass-1 empty placeholder (`HirFunction::placeholder` leaves
        // `body.result` at `None` and `body.stmts` empty).
        let returns_zero = grafted_fn.body.stmts.iter().any(|s| {
            matches!(
                &s.kind,
                HirStmtKind::Return(Some(e))
                    if matches!(e.kind, HirExprKind::IntLiteral(0))
            )
        });
        assert!(
            returns_zero,
            "the reconstructed `rank()` body must return the carried literal 0, got {:#?}",
            grafted_fn.body
        );
    }

    /// A class implementing `Rankable` that supplies its OWN `rank()`
    /// earns no metadata graft — `metadata_default_method_names` runs the
    /// same `ast_class_provides_method` own-member check the AST path
    /// uses, so the class body wins over the stdlib default here too.
    #[test]
    fn test_trait_default_no_metadata_graft_when_class_overrides_stdlib_default() {
        let src = "\
class Ranked : Rankable {\n\
    constructor() {}\n\
    fn rank(self) : i32 { return 7; }\n\
}\n\
";
        let hir = analyze_code(src).expect("overriding Rankable program compiles");
        let ranked = class_id(&hir, "Ranked");
        assert!(
            grafts_for(&hir, ranked).is_empty(),
            "an overriding class must not earn a metadata graft"
        );
    }
}
