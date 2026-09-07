//! Pass 1 — `RegisterVisitor`.
//!
//! Reserves `FunctionId` / `TypeId` slots for every top-level
//! declaration so subsequent passes can reference forward-declared
//! and mutually-recursive items by id rather than declaration
//! order. Each function gets a placeholder `HirFunction` pushed onto
//! `program.functions`; pass 3 (`LowerDeclarationsVisitor`) overwrites it.

use super::class_statics;
use super::global_const_eval::eval_global_const;
use super::{classify_use_bindings, reg_fn, reg_type, register_import_binding, SymbolImport};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::declaration_visitor;
use crate::hir_builder::expr::dispatch::calls::{checked_narrow, unchecked_index, vector_builtins};
use crate::hir_builder::type_def;
use axle_ast::declaration::{ClassDecl, ClassMember, ImplSelfBody, TraitDecl, TypePattern};
use axle_common::abi::mod_path;
use axle_diagnostics::Span;
use axle_hir::{naming, FunctionId, HirTypeDef, TypeId};
use std::collections::HashMap;

/// Pushes a placeholder `HirTypeDef` / `HirFunction` for every reserved
/// slot as it walks the AST. The slot is allocated up-front (not a bumped
/// counter) so a nested fn pushed during the same walk can't land at the
/// outer's reserved index; the reserved id is always the table length at
/// push time (`push_*` assigns it), so the visitor carries no id counter.
///
/// Carries the AST trait + class maps (indexed by name over the whole unit,
/// not declaration order) so [`on_class`](RegisterVisitor::on_class) can
/// reserve a `FunctionId` for every defaulted trait method the class omits —
/// the graft *decision* is taken here so a call lowered before the class is
/// declared still resolves the default (pass 3 fills the body).
pub(super) struct RegisterVisitor<'a> {
    pub(super) traits: HashMap<&'a str, &'a TraitDecl>,
    pub(super) classes: HashMap<&'a str, &'a ClassDecl>,
}

impl RegisterVisitor<'_> {
    /// Reserve a `TypeId` by pushing a placeholder `HirTypeDef` (a real slot
    /// up-front, so a lazily-synthesised type can't `push_type` onto this
    /// id); `LowerDeclarationsVisitor` overwrites it via `set_type`.
    fn take_type(&mut self, ctx: &mut LowerCtx, name: &str, span: Span) -> TypeId {
        let placeholder = HirTypeDef::Struct {
            name: name.to_string(),
            fields: Vec::new(),
            implements: Vec::new(),
            methods: Vec::new(),
            // A placeholder declares nothing; `set_type` overwrites it with the
            // real definition, which is where a template's parameters land.
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span,
        };
        ctx.program.push_type(placeholder)
    }

    /// Reserve a `TypeId` and bind the name — shared pre-registration of
    /// the simple type declarations (enum / trait / type-alias).
    fn register_type_name(&mut self, ctx: &mut LowerCtx, name: &str, span: Span) {
        let id = self.take_type(ctx, name, span);
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            name.to_string(),
            id,
            span,
        );
    }

    /// Reserve a `FunctionId` by pushing a placeholder `HirFunction` onto
    /// `program.functions`, overwritten by `LowerDeclarationsVisitor` (via
    /// `set_function`) once the real body is ready. The slot is allocated
    /// up-front, not as a deferred counter bump: otherwise a nested-fn push
    /// during the outer body walk would land at the outer's reserved slot
    /// and swap the two (a real miscompile — `outer()` and `another()` got
    /// each other's bodies).
    fn take_fn(&mut self, ctx: &mut LowerCtx, name: &str, span: Span) -> FunctionId {
        // `id` is left at its `Default`; `push_function` assigns the real
        // id (the vector length at push time), so a placeholder would mislead.
        let placeholder = axle_hir::HirFunction::placeholder(name.to_string(), span);
        ctx.program.push_function(placeholder)
    }
}

impl declaration_visitor::DeclarationVisitor for RegisterVisitor<'_> {
    fn on_function(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        f: &axle_ast::declaration::FunctionDecl,
        span: Span,
    ) {
        reject_reserved_fn_name(ctx, &f.name, span);
        let id = self.take_fn(ctx, &f.name, span);
        reg_fn(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            f.name.clone(),
            id,
            span,
        );
    }

    fn on_struct(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        s: &axle_ast::declaration::StructDecl,
        span: Span,
    ) {
        self.register_type_name(ctx, &s.name, span);
        // Reserve a `FunctionId` for every inherent struct method, mirroring
        // `on_class`. The per-declaration-position fids are the dispatch
        // source of truth (`class_method_decl_fids`), so an overload set does
        // not collapse onto the last IdTable write. Struct methods are static
        // free functions at the LLVM level (value receiver passed by pointer),
        // so the reserved slot is filled by pass 3's `on_struct` body lowering.
        let Some(id) = ctx.naming.ids.lookup_type(&s.name) else {
            return;
        };
        for m in &s.methods {
            let qualified = naming::qualify(&s.name, &m.name);
            let fid = self.take_fn(ctx, &qualified, span);
            ctx.naming.ids.insert_function(qualified, fid);
            ctx.naming
                .sigs
                .class_method_decl_fids
                .entry(id)
                .or_default()
                .push(fid);
        }
        // A defaulted trait method the struct omits is grafted as its own
        // (pointer-receiver) body — the value-type mirror of the class graft.
        type_def::reserve_struct_default_grafts(ctx, s, id, &self.traits, span);
    }

    fn on_class(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        c: &axle_ast::declaration::ClassDecl,
        span: Span,
    ) {
        let id = self.take_type(ctx, &c.name, span);
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            c.name.clone(),
            id,
            span,
        );
        // Flag the class a reference type now so a later signature sees
        // `HeapOwned<User>` even for a forward-referenced return type.
        ctx.naming.sigs.class_type_ids.insert(id);
        for m in &c.members {
            match m {
                ClassMember::Method(meth) => {
                    let qualified = naming::qualify(&c.name, &meth.name);
                    let fid = self.take_fn(ctx, &qualified, span);
                    // Methods can overload: the IdTable maps `class::method`
                    // to one fid (last write wins), but the dispatch source
                    // of truth is `class_method_decl_fids`, which keeps each
                    // overload's own per-declaration-position fid.
                    ctx.naming.ids.insert_function(qualified, fid);
                    ctx.naming
                        .sigs
                        .class_method_decl_fids
                        .entry(id)
                        .or_default()
                        .push(fid);
                }
                ClassMember::Constructor(_) => {
                    let ctor = naming::ctor_of(&c.name);
                    let fid = self.take_fn(ctx, &ctor, span);
                    reg_fn(&mut ctx.naming.ids, &mut ctx.errors, ctor, fid, span);
                }
                ClassMember::Destructor(_) => {
                    let dtor = naming::dtor_of(&c.name);
                    let fid = self.take_fn(ctx, &dtor, span);
                    reg_fn(&mut ctx.naming.ids, &mut ctx.errors, dtor, fid, span);
                }
                ClassMember::Field(f) if f.is_static => {
                    class_statics::register(ctx, &c.name, f);
                }
                ClassMember::Field(_) => {}
            }
        }
        // A class with a defaulted field and no constructor gets one, so the
        // initialiser has something to run in. The slot is reserved here
        // because ids are write-once and frozen before pass 3 — the lowering
        // asks the same predicate and fills exactly this slot.
        if crate::hir_builder::function::needs_synthetic_constructor(c) {
            let ctor = naming::ctor_of(&c.name);
            let fid = self.take_fn(ctx, &ctor, span);
            reg_fn(&mut ctx.naming.ids, &mut ctx.errors, ctor, fid, span);
        }
        type_def::reserve_trait_default_grafts(ctx, c, id, &self.traits, &self.classes, span);
    }

    fn on_trait(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        t: &axle_ast::declaration::TraitDecl,
        span: Span,
    ) {
        // A stdlib trait may already be synthesised from metadata (a class
        // that names it as a `: Trait` supertype pulled in
        // `synthesize_trait`). Re-registering would hit E0003; reuse the
        // existing TypeId, which `lower_declarations::on_trait` overwrites.
        if ctx.is_stdlib_module && ctx.naming.ids.lookup_type(&t.name).is_some() {
            return;
        }
        self.register_type_name(ctx, &t.name, span);
        // Reserve a slot per lowerable `impl Self` branch (pass 3 fills it),
        // keyed by branch index so the two stay aligned. Single-method
        // traits only; an `Expr`/`Block`/`Delegate` branch becomes a
        // dispatchable method, an `unsupported` body is skipped.
        if t.methods.len() != 1 {
            return;
        }
        for (idx, branch) in t.impl_self.iter().enumerate() {
            let lowerable = matches!(branch.pattern, TypePattern::Type(_))
                && matches!(
                    branch.body,
                    ImplSelfBody::Expr(_) | ImplSelfBody::Block(_) | ImplSelfBody::Delegate(_)
                );
            if !lowerable {
                continue;
            }
            let key = naming::impl_self_fn(&t.name, idx);
            let fid = self.take_fn(ctx, &key, branch.span);
            ctx.naming.ids.insert_function(key, fid);
        }
    }

    fn on_enum(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        e: &axle_ast::declaration::EnumDecl,
        span: Span,
    ) {
        self.register_type_name(ctx, &e.name, span);
        // Reserve a `FunctionId` for every inherent enum method, mirroring
        // `on_struct`. The per-declaration-position fids are the dispatch
        // source of truth (`class_method_decl_fids`); pass 3's `on_enum`
        // body lowering fills each reserved slot.
        let Some(id) = ctx.naming.ids.lookup_type(&e.name) else {
            return;
        };
        for m in &e.methods {
            let qualified = naming::qualify(&e.name, &m.name);
            let fid = self.take_fn(ctx, &qualified, span);
            ctx.naming.ids.insert_function(qualified, fid);
            ctx.naming
                .sigs
                .class_method_decl_fids
                .entry(id)
                .or_default()
                .push(fid);
        }
        // A defaulted trait method the enum omits is grafted as its own
        // (by-value-receiver) body — the enum mirror of the struct graft.
        type_def::reserve_enum_default_grafts(ctx, e, id, &self.traits, span);
    }

    fn on_type_alias(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        a: &axle_ast::declaration::TypeAliasDecl,
        span: Span,
    ) {
        self.register_type_name(ctx, &a.name, span);
    }

    fn on_use(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        u: &axle_ast::declaration::UseDecl,
        span: Span,
    ) {
        // Cross-crate `use <dep>::Item;` — the path root names a declared
        // dependency. Resolve each leaf against that crate's exports and
        // bind it for the call/type resolvers, instead of the stdlib
        // import path.
        if let Some(root) = u.path.first().map(|s| s.name.clone()) {
            if ctx.dep_aliases.contains_key(&root) {
                super::xcrate::register_xcrate_use(ctx, &root, &u.tree, span);
                return;
            }
        }

        // Module-form `use` aliases (`use std::math;` / `use std;`)
        // are already registered in `IdTable::module_aliases` by
        // `synthesize_module_namespace`. Only symbol-form leaves
        // (`use std::math::sqrt;`) flow through the regular
        // import-binding path.
        let (symbols, _modules) = classify_use_bindings(&u.path, &u.tree, &ctx.stdlib_meta);
        for import in symbols {
            let SymbolImport {
                alias,
                name,
                written_module,
            } = import;
            // `__`-prefixed symbols are stdlib-internal — reject any
            // `use` that names one as alias or target.
            if !ctx.is_stdlib_module
                && (alias.starts_with(naming::INTERNAL_PREFIX)
                    || name.starts_with(naming::INTERNAL_PREFIX))
            {
                ctx.errors
                    .push(SemanticError::reserved_internal_identifier(&name, span));
                continue;
            }
            if !stdlib_path_holds(ctx, &written_module, &name, span) {
                continue;
            }
            register_import_binding(
                &mut ctx.naming.ids,
                &ctx.stdlib_meta,
                &mut ctx.errors,
                &alias,
                &name,
                span,
            );
        }
    }

    fn on_variable(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        v: &axle_ast::declaration::VariableDecl,
        span: Span,
    ) {
        // Reject a name already claimed in any namespace. `insert_global`
        // is a raw last-write-wins `HashMap::insert`, so without this guard
        // a redeclared global would compile, orphan a `HirGlobal`, and bias
        // resolution to the last declaration — the E0003 `reg_fn` raise.
        if ctx.naming.ids.is_name_taken(&v.name).is_some() {
            ctx.err(SemanticError::duplicate_declaration(&v.name, span));
            return;
        }
        let (ty, init) = eval_global_const(ctx, v, span);
        // `push_global` mints the id from `globals.len()` in its home,
        // so the id↔slot mapping stays a single source of truth.
        let id = ctx.program.push_global(axle_hir::HirGlobal {
            id: axle_hir::GlobalId::default(),
            name: v.name.clone(),
            ty: ty.clone(),
            init,
            span,
        });
        ctx.naming.ids.insert_global(v.name.clone(), id, ty);
    }
}

/// Does the module path the author wrote actually hold `name`?
///
/// Only a `std`-rooted path is answered. A dependency alias is checked where it
/// is understood, by `xcrate::register_xcrate_use` (`crate_item_not_found`).
///
/// **Nothing checks a `crate::`-rooted or bare path here**, and no project
/// resolver does it either. What such a path binds is caught later and
/// elsewhere: a single-crate build concatenates its modules, so the leaf name
/// either resolves to a real declaration or resolves nowhere — and a call to a
/// name that resolves nowhere is E0002 at the call site
/// (`calls::free_function`). An *unused* import of a name that exists nowhere
/// is still silent; that is a gap, not a mechanism.
///
/// The rule is [`axle_hir::stdlib_metadata::StdlibMetadata::resolve_import`]:
/// the module named exactly, or any module below it. *Below* is what makes a
/// short path a feature — `use std::libc::malloc;` reaches `std/libc/mem` —
/// and the pair together is what makes a wrong path an error.
///
/// The module it resolves to is *also* what decides which declaration a `use`
/// means when two modules declare the same name — `std/io`'s
/// `trait InputStream` against `std/net`'s class of that name. That selection
/// is made where the declaration is materialised
/// (`synthesis::synthesize_imports`), from the same written path, so this
/// function answers only the yes/no it is asked.
fn stdlib_path_holds(ctx: &mut LowerCtx, written_module: &str, name: &str, span: Span) -> bool {
    if written_module.split('/').next() != Some(mod_path::STD_ROOT) {
        return true;
    }
    // No library loaded at all — a bootstrap or a harness built without the
    // metadata blob. Refusing every import here would not be strictness, it
    // would be answering a question nothing was asked: there is no library to
    // be absent from.
    if ctx.stdlib_meta.modules.is_empty() {
        return true;
    }
    if ctx
        .stdlib_meta
        .resolve_import(written_module, name)
        .is_some()
    {
        return true;
    }
    // A class member named as if it were a free function is a different
    // mistake, and the call site already words it better than a path error
    // could: it names the class and shows the `Class::member(...)` form. Let
    // the binding through so that diagnostic is the one the author reads.
    if ctx.stdlib_meta.resolves_as_member(written_module, name) {
        return true;
    }
    let written = written_module.replace('/', "::");
    let err = match ctx.stdlib_meta.symbol_home(name) {
        Some(home) => {
            let home = home.replace('/', "::");
            SemanticError::import_not_under_path(name, &written, &home, span)
        }
        None => SemanticError::import_names_nothing(name, &written, span),
    };
    ctx.errors.push(err);
    false
}

/// Refuse a user `fn` declared under a name a call never resolves to it:
/// a prelude name, an intrinsic's (`getUnchecked` / `setUnchecked`), or a
/// SIMD literal constructor's (`f32x8`, …). Each of those is intercepted by
/// name ahead of every user function, so a declaration under it is
/// unreachable — refused where it is written, top-level or nested, rather
/// than silently shadowed at each call. The stdlib itself is allowed: the
/// prelude lives inside it.
pub(crate) fn reject_reserved_fn_name(ctx: &mut LowerCtx, name: &str, span: Span) {
    if ctx.is_stdlib_module {
        return;
    }
    // One declaration, one diagnostic. A name in both sets is refused for the
    // same reason twice, and the prelude message is the one that names
    // something the author can look up, so it goes first.
    if ctx.prelude_has(name) {
        ctx.err(SemanticError::prelude_name_reserved(name, span));
    } else if unchecked_index::is_reserved_intrinsic_name(name)
        || checked_narrow::is_reserved_intrinsic_name(name)
        || vector_builtins::is_reserved_construct_name(name)
    {
        ctx.err(SemanticError::reserved_intrinsic_name(name, span));
    }
}
