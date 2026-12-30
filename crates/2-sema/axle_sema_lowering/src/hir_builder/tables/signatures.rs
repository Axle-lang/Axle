//! Signature-side naming tables: what sema knows about a declared item's
//! *shape* — its field layout, its method overloads, its per-type dispatch
//! table — and the member records those maps hold ([`FieldLayoutEntry`],
//! [`MethodEntry`], and the [`Sight`] visibility triple they project). The
//! sibling `names` module answers the other question: *which* item a name
//! denotes.
//!
//! A lookup by name and a lookup of a resolved item's members are read by
//! different callers and change for different reasons, which is why the two
//! live apart (CONV-017).

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::ty::HirType;

use axle_ast::declaration::{ClassBody, ClassMember, FunctionDecl};

use super::names::IdTable;
use crate::hir_builder::module_key::ModuleKey;

/// The three facts that answer who may see a field, together and `Copy`.
///
/// They travel as a unit from the layout entry to the rule and on to the
/// diagnostic, and they are the only part of an entry either of those
/// reads — so they cross as one value rather than as three positionals
/// out of a borrow the diagnostic cannot outlive.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sight {
    /// The rung, already resolved for the declaration form.
    pub visibility: axle_ast::declaration::Visibility,
    /// The module that declared the field.
    pub declared_in: ModuleKey,
    /// The class that declared it, or `None` for a synthesised field.
    pub declared_by: Option<TypeId>,
}

/// One record in a type's field layout.
#[derive(Debug, Clone)]
pub(crate) struct FieldLayoutEntry {
    pub name: String,
    pub ty: HirType,
    /// Captured from the AST `StructField.visibility` at registration
    /// time so the field-access and field-write paths can enforce it.
    pub visibility: axle_ast::declaration::Visibility,
    /// The module that **declared** this field — not the module of the
    /// class the layout is keyed on. A flattened layout carries a base's
    /// fields, and a private field belongs to whoever wrote it rather
    /// than to whichever subclass inherited it across a file boundary.
    pub declared_in: ModuleKey,
    /// The class that declared it, read by the same rule and for the same
    /// reason: without a marker a field belongs to its own class, and the
    /// layout is keyed on whichever subclass inherited it. `None` for a
    /// field the compiler synthesised, which user code cannot name.
    pub declared_by: Option<TypeId>,
    /// The base class whose layout places this slot, `None` for a slot the class
    /// adds itself. Written by the composer of a base and its subclass alone
    /// (`type_def::layout`), and read through [`Self::owner_in`].
    pub inherited_from: Option<TypeId>,
    /// `readonly` field — `lvalue::convert` rejects writes outside the
    /// owning class's constructor.
    pub is_readonly: bool,
    /// The declaration's `= expr`, kept as source so a struct literal that
    /// omits this field can lower it **at the literal's site**.
    ///
    /// It is source, not a lowered `HirExpr`, because that is what it means: a
    /// default stands in for what the author would otherwise have written in
    /// the literal, so it is evaluated where the literal is — once per
    /// construction, in that scope, with that scope's diagnostics. Lowering it
    /// once at the declaration would share one node across every site, and a
    /// shared `HirNodeId` collides in any pass that memoises on one.
    pub default: Option<axle_ast::expression::Expression>,
}

impl FieldLayoutEntry {
    /// The class every access to this slot names, whichever subclass it goes
    /// through: `class`, whose layout holds the entry, or the base it comes from.
    pub(crate) fn owner_in(&self, class: TypeId) -> TypeId {
        self.inherited_from.unwrap_or(class)
    }

    /// The visibility facts, lifted out of the borrow.
    pub(crate) fn sight(&self) -> Sight {
        Sight {
            visibility: self.visibility,
            declared_in: self.declared_in,
            declared_by: self.declared_by,
        }
    }
}

/// One record in a class's method table — the method's analogue of a
/// [`FieldLayoutEntry`], carrying the same visibility triple so one resolver
/// answers for both kinds of member.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MethodEntry {
    pub method: MethodId,
    pub function: FunctionId,
    /// The rung, already resolved for the declaration form it was written on
    /// (`hir_builder::visibility::resolve_rung`).
    pub visibility: axle_ast::declaration::Visibility,
    /// The module that declared the method.
    pub declared_in: ModuleKey,
}

impl MethodEntry {
    /// The visibility triple, completed by the class the table is keyed on.
    ///
    /// `declared_by` is not stored: it *is* that key, and resolution already
    /// returns it — a second copy could only disagree with the first.
    pub(crate) fn sight(&self, declared_by: TypeId) -> Sight {
        Sight {
            visibility: self.visibility,
            declared_in: self.declared_in,
            declared_by: Some(declared_by),
        }
    }
}

/// Phase-2 output: shape information for every type and function
/// reachable in the program.
///
/// Filled incrementally as `pre_passes::lower_declarations` walks each
/// declaration, and consumed by the expression-level type checks
/// in `hir_builder/expr/`.
#[derive(Default)]
pub(crate) struct SignatureTable {
    /// Field layout for every struct / class TypeId. The entry's
    /// position in the Vec is its HIR `Field.index`.
    pub field_layouts: HashMap<TypeId, Vec<FieldLayoutEntry>>,
    /// The type names each struct's field defaults spell, with what the
    /// declaring scope resolves them to. A default is lowered at the
    /// literal's site, which may not know those names: this is what the site
    /// reads them through (see `type_def::field_default::declaring_scope_of`).
    pub default_scopes: HashMap<TypeId, Vec<(String, TypeId)>>,
    /// Method table for every class TypeId. Maps method name to
    /// the list of `(MethodId, FunctionId)` overloads — multiple
    /// entries when the class has overloaded methods (e.g.
    /// `Console::println(string)` and `Console::println(i32)`).
    /// The `MethodId` is the position in the class's method list;
    /// the `FunctionId` is where the body lives on
    /// `HirProgram.functions`.
    pub method_tables: HashMap<TypeId, HashMap<String, Vec<MethodEntry>>>,
    /// TypeIds that correspond to `class` declarations (as opposed
    /// to `struct`). Used by `resolve_type` to emit
    /// `HeapOwned(User(id))` instead of bare `User(id)` for named
    /// class types — classes are always reference types in Axle.
    pub class_type_ids: HashSet<TypeId>,
    /// TypeIds that correspond to `trait` declarations. A trait is the one user
    /// type whose application is *not* monomorphised: `Source<i32>` names the
    /// same `TypeId` as `Source`, so the resolver has to know the name denotes
    /// a trait to build the application at all (`HirType::TraitObject`).
    ///
    /// Flagged in pass 1 beside `class_type_ids`, for the same reason: a
    /// declaration below its use is still a reservation, and a reservation
    /// carries no contents to read the kind from.
    pub trait_type_ids: HashSet<TypeId>,
    /// Per-class declaration-order map : the i-th entry is the
    /// `FunctionId` reserved by `preregister_ids` for the i-th
    /// `ClassMember::Method` in source order. Consumed by
    /// `lower_decls::on_class` to write each overload's body to
    /// its own slot — the IdTable's `<class>::<method>` key can only
    /// hold one fid, so it collapses overloads onto the last
    /// declared. Without this side table, `Hasher.hash(i64)` and
    /// `Hasher.hash(i32)` both bodied into the same slot and
    /// every dispatch routed to whichever overload won the
    /// IdTable race.
    pub class_method_decl_fids: HashMap<TypeId, Vec<axle_hir_core::ids::FunctionId>>,
    /// Per-class declaration-order map : the i-th entry is the `FunctionId`
    /// reserved by `preregister_ids` for the i-th `ClassMember::Constructor` in
    /// source order. A class may declare several constructors, each reserved
    /// under its own indexed key (`naming::ctor_of_indexed`); the IdTable's
    /// canonical `Class::__ctor` key holds only the first, so this side table is
    /// what pairs each constructor with its lowered body.
    pub class_ctor_decl_fids: HashMap<TypeId, Vec<axle_hir_core::ids::FunctionId>>,
    /// Every user class's and exception's resolved `: Base, Trait` clause,
    /// written by `pre_passes::preregister_inheritance` before any body lowers and
    /// taken by the declaration's own lowering. Resolved once: the resolution
    /// reports its diagnostics and records each trait edge's arguments, which a
    /// second resolution would repeat.
    pub inheritance: HashMap<TypeId, InheritanceClause>,
}

/// A class's or an exception's resolved inheritance clause.
#[derive(Debug, Clone, Default)]
pub(crate) struct InheritanceClause {
    /// The base class, when the clause names one.
    pub base: Option<TypeId>,
    /// The traits the clause lists, in source order.
    pub traits: Vec<TypeId>,
}

impl SignatureTable {
    /// Pair every `ClassMember::Method` of `decl`, in source order, with
    /// the `FunctionId` `preregister_ids` reserved for it (the i-th method
    /// member ↦ `class_method_decl_fids[id][i]`). Both the metadata and
    /// body class walks consume this single iterator, so the positional
    /// `(method, fid)` matching lives in one place; a `None` fid (more
    /// method members than reserved slots) is a pre-pass bug the caller
    /// turns into `pre_pass_missing`. Non-method members are filtered out.
    pub(crate) fn class_methods_with_fids<'d>(
        &self,
        id: TypeId,
        decl: ClassBody<'d>,
    ) -> impl Iterator<Item = (&'d FunctionDecl, Option<FunctionId>)> {
        // Snapshot the reserved fids into an owned `Vec` so the returned
        // iterator borrows only `decl` (the method references), not `self`
        // — letting the caller hold `&mut ctx` while consuming it.
        let fids: Vec<FunctionId> = self
            .class_method_decl_fids
            .get(&id)
            .cloned()
            .unwrap_or_default();
        decl.members
            .iter()
            .filter_map(|m| match m {
                ClassMember::Method(fd) => Some(fd),
                _ => None,
            })
            .enumerate()
            .map(move |(i, fd)| (fd, fids.get(i).copied()))
    }

    /// The overload list registered for `method` on `class`, or
    /// `None` when the class declares no method of that name. Callers
    /// walk the inheritance chain via [`axle_hir::program::HirProgram::base_chain`]
    /// and query each class in turn instead of indexing the nested
    /// maps inline.
    pub(crate) fn method_overloads(&self, class: TypeId, method: &str) -> Option<&[MethodEntry]> {
        self.method_tables
            .get(&class)?
            .get(method)
            .map(Vec::as_slice)
    }
}

/// Façade combining [`IdTable`] (phase 1) and [`SignatureTable`]
/// (phase 2) — kept so existing call sites that reach
/// `ctx.naming.<field>` continue to compile. New code should consume
/// `&IdTable` or `&SignatureTable` directly.
#[derive(Default)]
pub(crate) struct NamingCache {
    pub ids: IdTable,
    pub sigs: SignatureTable,
}

impl NamingCache {
    /// Resolve a named user type to its `HirType`, auto-wrapping
    /// classes (vs structs) in `HeapOwned` because Axle classes are
    /// reference types. Returns `None` when the name is unregistered
    /// — callers decide whether to emit `E0014` or fall back to
    /// `HirType::Error`.
    pub(crate) fn resolve_user_type(&self, name: &str) -> Option<HirType> {
        resolve_user_type_in(&self.ids, &self.sigs, name)
    }

    /// The `FunctionId` reserved for each method `decl` declares, in
    /// declaration order — `None` where the pre-pass reserved none, which the
    /// caller reports.
    ///
    /// The two tables the answer needs sit on either side of this cache: the
    /// class's `TypeId` in `ids`, its reserved fids in `sigs`. Joining them is
    /// the cache's job, not the caller's — asked inline it comes out as a
    /// `lookup_type(…).map(|id| …collect()).unwrap_or_default()`, which is
    /// four levels of table plumbing wrapped around one question.
    ///
    /// Positional, deliberately: the fid list is indexed by the method's
    /// position among the declaration's *methods*, which is what
    /// [`SignatureTable::class_methods_with_fids`] pairs. A caller walking all
    /// members counts methods separately from fields and ctors.
    pub(crate) fn class_method_fids(&self, decl: ClassBody<'_>) -> Vec<Option<FunctionId>> {
        let Some(id) = self.ids.declared_type(decl.name) else {
            return Vec::new();
        };
        self.sigs
            .class_methods_with_fids(id, decl)
            .map(|(_, fid)| fid)
            .collect()
    }
}

/// Free-function version of [`NamingCache::resolve_user_type`] for
/// call sites that hold the sub-tables borrowed separately
/// (e.g. `types::ResolveCtx`).
pub(crate) fn resolve_user_type_in(
    ids: &IdTable,
    sigs: &SignatureTable,
    name: &str,
) -> Option<HirType> {
    ids.lookup_type(name).map(|id| {
        if sigs.class_type_ids.contains(&id) {
            HirType::HeapOwned(Box::new(HirType::User(id)))
        } else {
            HirType::User(id)
        }
    })
}
