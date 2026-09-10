//! Signature-side naming tables: what sema knows about a declared item's
//! *shape* — its field layout, its method overloads, its per-type dispatch
//! table — as opposed to `super`'s name → id maps, which only answer *which*
//! item a name denotes.
//!
//! Split from `tables.rs` when the two concerns together passed the file cap
//! (CONV-017): a lookup by name and a lookup of a resolved item's members are
//! read by different callers and change for different reasons.

use std::collections::{HashMap, HashSet};

use axle_hir::{FunctionId, HirType, TypeId};

use super::{FieldLayoutEntry, IdTable, MethodEntry};

/// Phase-2 output: shape information for every type and function
/// reachable in the program.
///
/// Filled incrementally as `passes::lower_declarations` walks each
/// declaration, and consumed by the expression-level type checks
/// in `hir_builder/expr/`.
#[derive(Default)]
pub(crate) struct SignatureTable {
    /// Field layout for every struct / class TypeId. The entry's
    /// position in the Vec is its HIR `Field.index`.
    pub field_layouts: HashMap<TypeId, Vec<FieldLayoutEntry>>,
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
    /// Per-class declaration-order map : the i-th entry is the
    /// `FunctionId` reserved by `preregister_ids` for the i-th
    /// `ClassMember::Method` in source order. Consumed by
    /// `lower_decls::on_class` to write each overload's body to
    /// its own slot — the IdTable's `class::method` key can only
    /// hold one fid, so it collapses overloads onto the last
    /// declared. Without this side table, `Hasher.hash(i64)` and
    /// `Hasher.hash(i32)` both bodied into the same slot and
    /// every dispatch routed to whichever overload won the
    /// IdTable race.
    pub class_method_decl_fids: HashMap<TypeId, Vec<axle_hir::FunctionId>>,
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
        decl: &'d axle_ast::declaration::ClassDecl,
    ) -> impl Iterator<Item = (&'d axle_ast::declaration::FunctionDecl, Option<FunctionId>)> {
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
                axle_ast::declaration::ClassMember::Method(fd) => Some(fd),
                _ => None,
            })
            .enumerate()
            .map(move |(i, fd)| (fd, fids.get(i).copied()))
    }

    /// The overload list registered for `method` on `class`, or
    /// `None` when the class declares no method of that name. Callers
    /// walk the inheritance chain via [`axle_hir::HirProgram::base_chain`]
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
    pub(crate) fn class_method_fids(
        &self,
        decl: &axle_ast::declaration::ClassDecl,
    ) -> Vec<Option<FunctionId>> {
        let Some(id) = self.ids.lookup_type(&decl.name) else {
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
