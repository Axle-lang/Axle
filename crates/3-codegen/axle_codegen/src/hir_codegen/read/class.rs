//! Facts about a class: its provenance, its layout policy, and the members
//! sema nominated for it.
//!
//! Read by the pass-1 type declaration, by the allocation pipeline, and by the
//! RTTI / exception lowerers.

use axle_hir::{FunctionId, HirType, HirTypeDef, LayoutRepr, RttiLayout, TypeId};

use crate::hir_codegen::ProgramCodegen;

/// The permutation sema assigned `id`'s fields, in declaration order, or
/// `None` when the type is laid out as written.
///
/// **The only reader of the map**, and therefore the only place the table's
/// applicability is decided. Two readers with two admissibility rules is how a
/// layout gets applied to the struct body and not to an access, or the reverse:
/// each would be locally reasonable and together they would place two fields on
/// one slot, silently. So the length agreement with the type's own field list
/// is checked here, once, and every consumer inherits the same answer.
///
/// An absent — or inapplicable — entry *is* the identity permutation, which is
/// what makes a type sema declined, or a program compiled before the analysis
/// existed, lay out exactly as declared.
pub(in crate::hir_codegen) fn field_slots<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> Option<&'hir [u32]> {
    let slots = cg.hir.field_slots.get(&id)?;
    (slots.len() == field_count(cg, id)).then_some(slots.as_slice())
}

/// The layout `id` declared, if it declared one.
///
/// Absent is the answer for every ordinary type: the compiler arranged it, and
/// codegen emits whatever arrangement `field_slots` reports. Present means the
/// arrangement is a promise to something outside the program, and the one thing
/// codegen has to do differently about it is the packed flag on the struct body
/// — LLVM takes that as a property of the type rather than as an arrangement it
/// can be handed.
pub(in crate::hir_codegen) fn layout_repr(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<LayoutRepr> {
    cg.hir.layout_repr.get(&id).copied()
}

/// The physical slot a field of `id` occupies, given its declaration index.
///
/// Derived from [`field_slots`] rather than from the map, so a table this
/// codegen would not apply wholesale is not applied piecewise either.
pub(in crate::hir_codegen) fn field_slot(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
    logical: u32,
) -> u32 {
    field_slots(cg, id)
        .and_then(|slots| slots.get(logical as usize).copied())
        .unwrap_or(logical)
}

/// The class stored **inside** `host` at declaration index `logical`, or `None`
/// when that field holds a pointer like every other one.
///
/// **The only reader of `inline_fields`**, for the reason [`field_slots`] is
/// the only reader of its map: the layout of the struct body and the addressing
/// of one of its fields are two consumers of one answer, and two consumers that
/// each decide applicability is how a field ends up laid out inline and
/// addressed as a pointer — a load of the first eight bytes of an object, with
/// no crash and no diagnostic.
///
/// So both the sema decision *and* the shape it needs are checked here, once. A
/// field sema chose whose type is not `HeapOwned<User>` answers `None`: the set
/// says which fields, the type says what they are, and inlining needs both to
/// agree.
pub(in crate::hir_codegen) fn inlined_child(
    cg: &ProgramCodegen<'_, '_>,
    host: TypeId,
    logical: u32,
) -> Option<TypeId> {
    if !cg
        .hir
        .inline_fields
        .get(&host)
        .is_some_and(|set| set.contains(&logical))
    {
        return None;
    }
    let fields = match cg.type_def(host)? {
        HirTypeDef::Struct { fields, .. }
        | HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. } => fields,
        _ => return None,
    };
    match &fields.get(logical as usize)?.ty {
        axle_hir::HirType::HeapOwned(inner) => match inner.as_ref() {
            axle_hir::HirType::User(child) => Some(*child),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `host` stores any child inline — the question the type declaration
/// asks to know whether its body must be emitted after its children's.
pub(in crate::hir_codegen) fn has_inlined_children(
    cg: &ProgramCodegen<'_, '_>,
    host: TypeId,
) -> bool {
    (0..field_count(cg, host) as u32).any(|i| inlined_child(cg, host, i).is_some())
}

/// How many stored fields `id` declares — the length any permutation of them
/// must have. Zero for a definition that stores none, which is also the length
/// no permutation can match, so such a type is never permuted.
/// The type field `logical` of `id` is **declared** at — the type a load of it
/// reads.
///
/// Not recoverable from the reading expression's own type once `?.` has wrapped
/// it. `x?.f` has type `T | null` whether `f` was declared `T` or already
/// `T | null`, because the two collapse into one type; peeling the result to
/// guess which was written loads an `i8` out of an `{ i1, i8 }` slot for the
/// second. The declaration is the only reading that tells them apart, so the
/// lowerer asks it rather than inferring from the shape it was handed.
pub(in crate::hir_codegen) fn field_type<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
    logical: u32,
) -> Option<&'hir HirType> {
    match cg.type_def(id)? {
        HirTypeDef::Struct { fields, .. }
        | HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. } => fields.get(logical as usize).map(|f| &f.ty),
        _ => None,
    }
}

fn field_count(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> usize {
    match cg.type_def(id) {
        Some(
            HirTypeDef::Struct { fields, .. }
            | HirTypeDef::Class { fields, .. }
            | HirTypeDef::Exception { fields, .. },
        ) => fields.len(),
        _ => 0,
    }
}

/// Whether `id` names a stdlib **handle** class: an instance is the `i64`
/// registry index the native side consumes, never a struct pointer. The single
/// answer to the question, so every consumer routes through one lookup.
pub(in crate::hir_codegen) fn is_stdlib_handle(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.stdlib_handle_classes.contains(&id)
}

/// The constructor of a stdlib handle class.
///
/// Nominated by the pass that synthesises the constructor, at the moment it
/// pushes the [`FunctionId`] into the class's `methods` — the only place that
/// knows by construction which entry is the constructor rather than a method
/// whose mangled symbol happens to end the same way. `None` for every
/// non-handle class, and for a handle class no constructor was registered for;
/// a consumer that needs one raises a typed internal error rather than
/// guessing, which is the difference between a diagnostic and a call into the
/// wrong FFI shim.
pub(in crate::hir_codegen) fn handle_ctor(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<FunctionId> {
    cg.type_def(id)
        .and_then(|d| d.class_facts())
        .and_then(|f| f.handle_ctor)
}

/// Whether `id` names a stdlib **exception** class, whose `TypeId` in this
/// compilation differs from the one the stdlib build gave it — so a `throw`
/// must route through the runtime's name→id registry for a `catch` to match
/// across the boundary.
pub(in crate::hir_codegen) fn is_stdlib_exception(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.stdlib_exception_classes.contains(&id)
}

/// The declared name of `id` when it is an exception definition, for the
/// runtime's name→id registry lookup. `None` for every other type-def.
pub(in crate::hir_codegen) fn exception_name<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> Option<&'hir str> {
    match cg.type_def(id) {
        Some(HirTypeDef::Exception { name, .. }) => Some(name.as_str()),
        _ => None,
    }
}

/// The declared name of `id`, for any type-def that has one.
///
/// The identity a name gives is the one that survives being written into
/// LLVM metadata: a `TypeId` is minted in registration order *within one
/// compilation*, and the stdlib compiles each module separately before the
/// blobs are merged. Anything keyed on the id and emitted into the module
/// therefore means a different type after the merge. See
/// [`crate::labels::ll_tbaa_struct_node`].
pub(in crate::hir_codegen) fn type_name<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> Option<&'hir str> {
    match cg.type_def(id)? {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Alias { name, .. } => Some(name.as_str()),
    }
}

/// The identity of `id` that survives leaving this compilation:
/// `"std/net.SocketInputStream"` when sema knew the declaring module,
/// `"SocketInputStream"` when it did not.
///
/// A bare name is unique only by coincidence. Within one compilation the
/// coincidence is caught — [`TbaaTree::struct_node`] refuses a name already
/// bound to a different layout, and the second type falls back to the flat
/// scheme. Across compilations nothing catches it: the stdlib compiles each
/// module to its own bitcode blob and the blobs are merged, and LLVM unifies
/// metadata type nodes by name. The module the type was **declared** in is the
/// discriminator, and it is stamped by sema
/// ([`HirProgram::type_modules`](axle_hir::HirProgram::type_modules)) rather
/// than derived here, so every compilation that mints a label for one type
/// mints the same one.
pub(in crate::hir_codegen) fn qualified_name(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<String> {
    let name = type_name(cg, id)?;
    Some(match cg.hir.type_module(id) {
        Some(module) => format!("{module}.{name}"),
        None => name.to_string(),
    })
}

/// Whether `id` is a throwable type — the distinct circuit whose hierarchy is
/// rooted at `Exception`, which is never dispatched by reading its RTTI tag and
/// whose layout keeps `message` at offset 0 for the runtime `ExceptionPayload`
/// ABI.
pub(in crate::hir_codegen) fn is_throwable(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.class_is_throwable(id)
}

/// Whether instances of `id` carry the `__type_id` RTTI header slot.
///
/// Read off [`RttiLayout`], stamped by sema's `hir_analyses::rtti_layout`.
/// [`RttiLayout::Tagless`] is a *proof* — no base, no subclass, no trait, never
/// the receiver of an `is` check or a trait dispatch, and not a frozen-layout
/// stdlib class — and only that proof drops the slot. Everything else keeps the
/// header, including a type carrying no class facts at all: dropping the header
/// from something observed through its tag makes every read take whatever the
/// first field happens to be as a type id.
///
/// This is the single reader behind both the layout that reserves the slot
/// (`decl_types`) and the addressing that finds it (`rtti_tag`), so the two can
/// only ever agree.
pub(in crate::hir_codegen) fn keeps_rtti_header(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    match cg.type_def(id).and_then(|d| d.class_facts()) {
        Some(facts) => matches!(facts.rtti, RttiLayout::Tagged),
        None => true,
    }
}

/// Whether a fresh instance of `id` needs its pre-constructor `memset(self, 0)`.
///
/// Read off `HirProgram::requires_zero_init`, stamped by sema's
/// `hir_analyses::zero_init`. An **absent key reads as `true`** — the same
/// conservative answer the analysis stamps for a type with no constructor, or
/// one whose constructor does not provably write every field. Skipping the
/// zeroing for such a type leaves a field to be read — or torn down — as a
/// garbage pointer.
///
/// The map is keyed over every aggregate the allocator can be handed, which is
/// wider than the set of definitions carrying [`axle_hir::ClassFacts`]: an
/// exception and a struct are both allocated through the same pipeline and
/// neither carries them. Reading the facts here would answer `Required` for
/// those, re-adding a `memset` the analysis proved dead.
pub(in crate::hir_codegen) fn needs_zero_init(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.requires_zero_init.get(&id).copied().unwrap_or(true)
}

/// The concrete implementers of trait `id` — the tag set an `x is id`
/// membership test accepts. Stamped by sema's `hir_analyses::trait_impl_closure`;
/// an empty closure folds the check to a constant `false`.
pub(in crate::hir_codegen) fn trait_implementers(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Vec<TypeId> {
    cg.hir.trait_impl_closure(id)
}

/// The class ids a `catch (e: id)` clause accepts — `id` plus its transitive
/// subclasses, from sema's `subclass_closure`.
///
/// A class with no recorded subclasses yields just itself, so a catch clause
/// always matches at least its own declared type. Mirrors the polymorphic
/// acceptance sema's `exception_check` validated, so the emitted id set and
/// the accepted set are the same fact.
pub(in crate::hir_codegen) fn catch_accepts(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Vec<TypeId> {
    cg.hir.catch_closure(id)
}

/// The `(class TypeId.0, name)` pairs `main` registers with the runtime's
/// exception-class table, so a native FFI throw can resolve `name → class_id`.
///
/// Only `HirTypeDef::Exception` carriers are registered: the runtime's
/// `axle_native_throw` lookup is keyed by exception name and never queries a
/// plain class (`Console` / `Math` / `Random`), so registering those would be
/// dead prologue.
///
/// Returned owned so the caller's per-class emission can re-borrow `cg`
/// mutably without holding the program borrow across the loop.
pub(in crate::hir_codegen) fn exception_registrations(
    cg: &ProgramCodegen<'_, '_>,
) -> Vec<(u32, String)> {
    cg.hir
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Exception { name, .. } => Some((id.0, name.clone())),
            _ => None,
        })
        .collect()
}

/// The `(class, concrete FunctionId)` rows for every class implementing
/// `trait_id`, at dispatch-row slot `method_index`.
///
/// Sorted by `TypeId.0` so the emitted dispatch switch has a deterministic
/// case order across builds. An empty result means no class implements the
/// trait, and the dispatch folds to its default arm.
pub(in crate::hir_codegen) fn trait_dispatch_rows(
    cg: &ProgramCodegen<'_, '_>,
    trait_id: TypeId,
    method_index: u32,
) -> Vec<(TypeId, FunctionId)> {
    let mut rows: Vec<(TypeId, FunctionId)> = cg
        .hir
        .trait_dispatch_rows
        .iter()
        .filter(|((tid, _), _)| *tid == trait_id)
        .filter_map(|((_, class), fids)| fids.get(method_index as usize).map(|f| (*class, *f)))
        .collect();
    rows.sort_by_key(|(class, _)| class.0);
    rows
}

/// Whether any class or exception in the program declares `id` as its base.
///
/// A base's fields are flattened into each subclass, so it shares physical
/// field offsets with them under distinct struct nodes — which disqualifies it
/// from a path-aware TBAA node.
pub(in crate::hir_codegen) fn has_subclass(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.types.iter().any(|(_, d)| {
        matches!(
            d,
            HirTypeDef::Class { base: Some(b), .. } | HirTypeDef::Exception { base: Some(b), .. }
                if *b == id
        )
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// The member registry — one lookup per question
// ─────────────────────────────────────────────────────────────────────────────
//
// `TypeIndices` is derived from the same `HirProgram` this surface reads, and
// is subject to the same rule: a lowerer that opens the table and branches
// inline is a lowerer deciding something. Each function below is *the* lookup
// of its map, so the answer a site gets is the answer every other site gets.
//
// The cost of not having had them is on record. "What is this class's base"
// was asked two ways — `expr/rtti.rs` walked `class_bases`, `alloc/heap.rs`
// walked the `HirTypeDef` — and the two are not the same map: `class_bases`
// holds an entry only for a def that reached `TypeIndices::compute` as a
// `Class` / `Exception`. They agree today, and nothing held them to it.

/// The destructor of `id`, or `None` when tearing an instance down runs none.
///
/// Nominated by `HirFunctionKind::Destructor { class }`, with a name-based
/// fallback for the stdlib's post-rewrite symbols — so a class whose `__dtor`
/// suffix was mangled away still resolves. **The only reader of the map**: an
/// instance released against a different answer than the one its allocation
/// was gated on is a mismatched free, and asking once is what makes the two
/// ends the same question rather than two that agree.
pub(in crate::hir_codegen) fn destructor(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<FunctionId> {
    cg.indices.destructors.get(&id).copied()
}

/// The constructor `id` declares — *its own*, never an inherited one. A
/// subclass that declares none answers `None` here; walking the chain for the
/// nearest ancestor's is a separate question with a separate answer, and
/// `alloc/heap.rs` asks it by iterating this one over [`base`].
pub(in crate::hir_codegen) fn constructor(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<FunctionId> {
    cg.indices.constructors.get(&id).copied()
}

/// The class `id` derives from — `None` for a root class, and equally `None`
/// for a `TypeId` that names no class at all.
///
/// The two absences are deliberately one answer: every consumer here walks
/// upward and stops, and a caller that distinguished them would be asking
/// whether a type is a class, which [`crate::hir_codegen::ProgramCodegen::type_def`]
/// answers directly.
pub(in crate::hir_codegen) fn base(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> Option<TypeId> {
    cg.indices.class_bases.get(&id).copied().flatten()
}

/// Every class in the program, in ascending `TypeId` order.
///
/// Sorted rather than in map order: the descendant scan that consumes this
/// emits a `(tag == c1) || …` chain, and a `HashMap`'s key order varies
/// run-to-run — which would make the build's IR differ from itself. The
/// boolean the chain computes is order-independent, so sorting costs nothing
/// but reproducibility.
pub(in crate::hir_codegen) fn all_classes(cg: &ProgramCodegen<'_, '_>) -> Vec<TypeId> {
    let mut out: Vec<TypeId> = cg.indices.class_bases.keys().copied().collect();
    out.sort_unstable();
    out
}
