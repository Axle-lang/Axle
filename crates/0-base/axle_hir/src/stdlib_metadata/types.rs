//! Shape definitions for the on-disk stdlib metadata blob.
//!
//! Pure data — no logic. Every type round-trips through bincode via
//! the derived serde impls. Methods on [`StdlibMetadata`] live in
//! [`super`] (lookups + builders / defaults).
//!
//! Two properties hold of every type below, so neither is restated per item:
//!
//! - **A variant's position is its wire tag.** Bincode writes each enum's
//!   discriminant, so appending or reordering a variant is a breaking schema
//!   change and requires bumping [`CURRENT_SCHEMA_VERSION`] — `decode_checked`
//!   reads the blob back positionally, so an older one would bind the wrong
//!   variant with no error.
//! - **A map carrying `serialize_with = "serialize_map_sorted"` is written
//!   key-sorted**, which is what makes the blob bytes a function of the
//!   container's *contents* rather than of a `HashMap`'s draw from
//!   `RandomState`. [`serialize_map_sorted`] carries the roundtrip-stability
//!   invariant that rests on it.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::{PassId, Reason, Stamped};

/// Serialize a `HashMap` in **canonical key-sorted order** so the bincode
/// wire bytes are a pure function of the map's *contents*, not of the
/// per-instance seed a `std::collections::HashMap` draws from `RandomState`.
///
/// A `HashMap`'s `.iter()` order varies between two structurally-equal
/// instances (each gets a distinct random seed), and serde serializes a map
/// in iteration order. Encoding the same logical map from two different
/// instances — the original blob and a fresh `decode` of it — would otherwise
/// emit the entries in different orders, i.e. different bytes for the same
/// value. That breaks the `stdlib_meta.bin` roundtrip-stability invariant
/// (`encode(v) == encode(decode(encode(v)))`) the metadata fuzzer guards.
///
/// Sorting by key removes the seed dependence. No companion
/// `deserialize_with` is needed: the wire shape is an ordinary bincode map
/// (length-prefixed entries), which `Deserialize` reads back into a
/// `HashMap` regardless of order — so existing blobs stay decodable and the
/// schema version is unchanged.
fn serialize_map_sorted<S, K, V>(map: &HashMap<K, V>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
    K: Serialize + Ord,
    V: Serialize,
{
    use serde::ser::SerializeMap;
    let mut entries: Vec<(&K, &V)> = map.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut map_ser = serializer.serialize_map(Some(entries.len()))?;
    for (k, v) in entries {
        map_ser.serialize_entry(k, v)?;
    }
    map_ser.end()
}

/// Current on-disk schema version. Increment on any breaking
/// change to the shapes below — including a layout change of any
/// serialized HIR payload (e.g. the loop payloads carrying their
/// optimisation fields grouped in `HirLoopMeta`).
///
/// The per-version log — what changed, why the bytes move, and what the
/// mis-decode would have cost — lives beside this file in
/// `METADATA_VERSIONS.md`. **Read it before bumping, and add an entry when you
/// do**: the number alone says a blob is stale, not which shape moved under it.
pub const CURRENT_SCHEMA_VERSION: u32 = 72;

/// Top-level container — everything `axle.exe` needs to know about
/// its stdlib, bincode-serialized into a single blob.
#[derive(Debug, Serialize, Deserialize)]
pub struct StdlibMetadata {
    /// See `CURRENT_SCHEMA_VERSION`.
    pub schema_version: u32,
    /// All compiled stdlib modules, keyed by module path
    /// (`"std/io"`, `"std/system"`, …).
    pub modules: Vec<StdlibModule>,
    /// The prelude — fns and types auto-imported into every user
    /// file.
    pub prelude: PreludeSpec,
    /// Compiler-lowered intrinsics by role (e.g.
    /// `InternalRole::StringConcat` → `"std/text::__string_concat"`).
    #[serde(serialize_with = "serialize_map_sorted")]
    pub internal_functions: HashMap<InternalRole, QualifiedName>,
    /// Lazy O(1) class lookup index, built on first call to
    /// [`StdlibMetadata::find_class_any_module`]. A plain per-`use`
    /// linear scan is O(M × C); this index collapses it to one hash
    /// probe. Cached as `(module_idx, class_idx)` because returning
    /// `&HirClassExport` directly would borrow from `self.modules`
    /// and conflict with the cell's interior borrow on first init.
    ///
    /// `serde(skip)` keeps the serialized blob unchanged — the
    /// index is derived state, not authoritative.
    #[serde(skip)]
    pub(super) class_index: OnceLock<HashMap<String, (usize, usize)>>,
}

/// Manual `Clone` so `class_index` is never copied: it caches
/// `(module_idx, class_idx)` pairs computed against *this* value's
/// `modules`. A caller clones a base blob and then mutates the clone's
/// `modules` (the stdlib build appends the pre-discovered modules), which
/// would leave a copied index pointing at the wrong slots. Resetting the
/// cell to `OnceLock::new()` makes the clone re-derive its index lazily
/// against its own `modules` — safe by construction.
impl Clone for StdlibMetadata {
    fn clone(&self) -> Self {
        Self {
            schema_version: self.schema_version,
            modules: self.modules.clone(),
            prelude: self.prelude.clone(),
            internal_functions: self.internal_functions.clone(),
            class_index: OnceLock::new(),
        }
    }
}

/// One module's worth of metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StdlibModule {
    /// E.g. `"std/io"`.
    pub path: String,
    /// Functions, types, classes declared in this module.
    pub hir: HirModuleExport,
}

/// Export view of one HIR module. Deliberately flat and
/// tree-allocation-free — the full bodies of non-native functions
/// live inside `stdlib.bc`, not here.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HirModuleExport {
    pub types: Vec<HirTypeExport>,
    pub functions: Vec<HirFunctionExport>,
    pub classes: Vec<HirClassExport>,
    /// `#[serde(default)]` so older blobs without this field
    /// deserialise as "no traits".
    #[serde(default)]
    pub traits: Vec<HirTraitExport>,
    /// Module-level `pub const` declarations. `#[serde(default)]` so a blob
    /// built before they crossed deserialises as "no constants".
    #[serde(default)]
    pub consts: Vec<HirConstExport>,
}

/// A type declared in a stdlib module (`struct`, `enum`,
/// `type` alias, …).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirTypeExport {
    pub name: String,
    pub kind: HirTypeExportKind,
    /// Raw `/** … */` doc text recovered from the `.axle` source at
    /// build time (description + `@tag` lines, framing stripped),
    /// surfaced by the LSP on hover / completion. `None` when the
    /// declaration carries no doc block.
    #[serde(default)]
    pub doc: Option<String>,
}

/// Flavour of a declared type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HirTypeExportKind {
    /// Struct with its declared fields, in layout order.
    ///
    /// The field record carries what a *literal* of the struct needs on the
    /// other side of the boundary, which is more than the type: the rung
    /// that decides whether a user may name the field, and the constant a
    /// field left out of the literal falls back to. Without the second, a
    /// stdlib struct is only writable by naming every field (E0743), which
    /// is exactly what a defaulted record exists to avoid.
    Struct { fields: Vec<HirStructFieldExport> },
    /// Enum with its backing integer type and `(variant, discriminant)`
    /// pairs in declaration order. The discriminants are carried (not
    /// re-derived positionally) so an explicit `Red = 5` survives the
    /// round-trip into a user compilation unit.
    Enum {
        backing: HirTypeRef,
        variants: Vec<(String, i64)>,
    },
    /// Type alias to another type.
    Alias { target: HirTypeRef },
    /// Opaque: user code never sees the inside — e.g. runtime
    /// handles represented as `i64` or `i32`.
    Opaque,
}

/// One field of an exported struct.
///
/// Separate from [`HirFieldExport`], which a class uses: a class's fields are
/// written by its constructor, so no default crosses with them. A struct's are
/// written by a literal, and the literal is on the other side.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirStructFieldExport {
    pub name: String,
    pub ty: HirTypeRef,
    pub visibility: Visibility,
    /// The declaration's `= <literal>`, when it has one.
    ///
    /// A constant and not an expression: what crosses is a value the
    /// consuming side re-materialises as a literal at each construction
    /// site, and an arbitrary expression would need its whole environment —
    /// the names it reads, the functions it calls — to come with it. A
    /// stdlib struct whose default is not a literal is refused at build
    /// time rather than exported half-way.
    #[serde(default)]
    pub default: Option<ConstDefault>,
}

/// A field default that survives the boundary: one literal.
///
/// The four shapes a stdlib option record needs. Anything else is a build
/// error where the struct is declared, so the refusal names the field rather
/// than surfacing as a missing default in somebody's user program.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ConstDefault {
    Int(i128),
    Float(f64),
    Bool(bool),
    Text(String),
}

/// A module-level `pub const` a stdlib module declares.
///
/// The fourth thing a `use` leaf can name, after a function, a class and a
/// type. Without it a constant is reachable only from the module that
/// declares it, so a sibling that needs the value copies it — the drift the
/// constant exists to prevent.
///
/// The value crosses as a [`ConstDefault`], for the reason a field default
/// does: what the consuming side re-materialises is a literal, and an
/// arbitrary expression would need its whole environment to come with it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirConstExport {
    pub name: String,
    pub ty: HirTypeRef,
    pub value: ConstDefault,
    /// Raw `/** … */` doc text, for the LSP.
    #[serde(default)]
    pub doc: Option<String>,
}

/// A class declared in a stdlib module, carrying its method
/// table.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HirClassExport {
    pub name: String,
    /// Declared fields with their visibility.
    pub fields: Vec<HirFieldExport>,
    /// Method names that live in the module's `functions` list
    /// under the mangled name `ClassName.methodName`.
    pub methods: Vec<String>,
    /// Raw `/** … */` doc text per method, index-aligned with
    /// `methods`. Empty (or shorter) when methods carry no docs.
    /// Surfaced by the LSP on hover / completion.
    #[serde(default)]
    pub method_docs: Vec<Option<String>>,
    /// Raw `/** … */` doc text for the class declaration itself.
    #[serde(default)]
    pub doc: Option<String>,
    /// Classes this one extends (transitively — first entry is
    /// the immediate parent).
    pub extends: Vec<String>,
    /// Traits it implements.
    pub implements: Vec<String>,
    /// Parameter types of the explicit `constructor(args) { … }`
    /// declared on the class, in source order. Empty for classes
    /// without an explicit constructor — the user-compilation sema
    /// then falls back to a zero-arg synthetic ctor (or, legacy,
    /// to a factory-derived signature).
    ///
    /// `#[serde(default)]` so old `stdlib_meta.bin` blobs without
    /// this field deserialise as "no explicit ctor" rather than
    /// failing the schema check.
    #[serde(default)]
    pub ctor_params: Vec<HirTypeRef>,
    /// Source parameter names of the explicit constructor, index-aligned
    /// with `ctor_params` (the receiver `self` slot is dropped). Backs the
    /// LSP's `new ClassName(` popup so each slot reads `host: string`
    /// rather than `p1: string`. May be shorter than `ctor_params` — the
    /// renderer falls back to a positional `p{i}` for a missing name.
    ///
    /// `#[serde(default)]` so old `stdlib_meta.bin` blobs without this
    /// field deserialise as "no names".
    #[serde(default)]
    pub ctor_param_names: Vec<String>,
    /// Exception class names the explicit constructor declares after its
    /// `!`, index-free — the error set a `new C(...)` propagates.
    ///
    /// Carried here rather than read back from the module function exports
    /// because a constructor is not one of them: they are filtered to names
    /// the AST declares at top level, and `Class::__ctor` is not. Carried as
    /// **names** for the reason [`HirFunctionExport::throws`] is: a stdlib
    /// module is compiled alone, so a cross-module exception degrades to
    /// `HirType::Error` in the HIR and only the name survives the trip.
    ///
    /// Empty means the constructor declares nothing — and it must only mean
    /// that. Read as "nothing" when it is really "not carried", the
    /// user-side ctor is synthesised as infallible, its call site compiles
    /// with no landing pad, and a `throw` in the body is swallowed.
    ///
    /// `#[serde(default)]` so an older blob deserialises as "declares
    /// nothing".
    #[serde(default)]
    pub ctor_throws: Vec<String>,
    /// Raw `/** … */` doc text of the explicit `constructor(...)`
    /// declaration. Backs the LSP's `new ClassName(` popup: its
    /// description becomes the signature-level documentation and each
    /// `@param <name> …` line binds to the matching parameter slot.
    /// `None` when the constructor carries no doc block.
    ///
    /// `#[serde(default)]` so old `stdlib_meta.bin` blobs without this
    /// field deserialise as "no ctor doc".
    #[serde(default)]
    pub ctor_doc: Option<String>,
    /// Type parameter names declared on the class (e.g.
    /// `["T"]` for `class ArrayList<T>`, `["K", "V"]` for
    /// `class HashMap<K, V>`). Empty for non-generic classes.
    ///
    /// When non-empty, the class is generic and its `methods`
    /// table is **uninstantiated** — codegen must mangle FFI
    /// call-sites through
    /// [`axle_common::abi::stdlib_symbol::mangle_generic_method`]
    /// with the per-call concrete `T` collapsed to its mono
    /// dimension (see `HirType::mono_dimension`).
    ///
    /// `#[serde(default)]` so legacy `stdlib_meta.bin` blobs
    /// without this field deserialise as "non-generic".
    #[serde(default)]
    pub generic_params: Vec<String>,
    /// The class's **full** method table in slot order — short member
    /// names, ctor/dtor included — as the stdlib build laid it out. A
    /// generic class's carried body addresses an internal `self.method(…)`
    /// call by `MethodId` (the slot), which is stdlib-build-relative; the
    /// user side filters the ctor out of [`Self::methods`] and appends it,
    /// so the slots shift. Synthesis re-maps each `MethodId` by matching
    /// this slot→name table against the user method table
    /// (`generic_template::remap_template_method_slots`). Empty for
    /// non-generic classes (their bodies link externally, no remap needed).
    #[serde(default)]
    pub method_slots: Vec<String>,
    /// The abstract instances the class's carried bodies, fields and signatures
    /// name (`ArrayListIterator<T0>` inside `ArrayList<T>`), dependencies first.
    /// Empty for a class that applies no generic class to its own parameters.
    ///
    /// A carried body names such an instance by its declared name, which no
    /// stdlib class carries: synthesis mints each entry before it resolves the
    /// class's fields and methods, so those names resolve.
    ///
    /// `#[serde(default)]` keeps the derive total; it is not a
    /// wire-compatibility mechanism (see the schema-version note above).
    #[serde(default)]
    pub abstract_instances: Vec<AbstractInstanceExport>,
    /// Which type circuit the declaration belongs to: `true` for an
    /// `exception`, `false` for a `class`. Written from the keyword — a
    /// [`crate::HirTypeDef::Exception`] on the lowered side, the AST's own
    /// exception declaration kind on the other — and read back by synthesis to
    /// rebuild the same variant on the user-compilation side.
    ///
    /// It exists because `HirTypeDef` is not serialized: without it, the
    /// circuit a declaration was stamped into could not cross the crate
    /// boundary, and throwability had to be re-derived from a hardcoded
    /// list of class names — a fact taken from the spelling instead of from
    /// the declaration. The circuit decides RTTI tag placement, so a wrong
    /// answer moves `message` off physical field 0.
    ///
    /// `#[serde(default)]` keeps the derive total; it is not a
    /// wire-compatibility mechanism (see the schema-version note above).
    #[serde(default)]
    pub is_exception: bool,
}

/// A generic class applied to type parameters of the class that names it —
/// `ArrayListIterator<T>` written inside `ArrayList<T>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AbstractInstanceExport {
    /// The instance's declared name (`ArrayListIterator<T0>`), the key the
    /// carried bodies' name tables use for it.
    pub name: String,
    /// The generic class it instantiates.
    pub template: String,
    /// Its arguments, naming the enclosing class's parameters as
    /// `HirTypeRef::TypeParam` and an earlier entry by its `name`.
    pub args: Vec<HirTypeRef>,
    /// Its method names in the stdlib build's slot order: what the `MethodId`
    /// of a call on it indexes, which the user-side table does not share.
    pub method_slots: Vec<String>,
}

/// A trait declared in a stdlib module — exposes the method
/// signatures sema needs to validate `class X implements Y` and to
/// type-check arguments to functions taking the trait (`Channel`
/// alongside `Closeable`).
///
/// A defaulted method's body **is** carried, per method, on
/// [`HirTraitMethodExport::default_body`] (with its companion
/// [`HirTraitMethodExport::default_body_refs`] name table). That lets a
/// class in a user compilation that `implements` the trait and omits the
/// method inherit the default body cross-crate, the same way an
/// in-unit `TraitDecl` default is grafted.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HirTraitExport {
    pub name: String,
    /// Type parameter names the trait declares (`["T"]` for
    /// `trait Iterator<T>`). A method slot naming one is exported as
    /// `HirTypeRef::TypeParam(i)` at that position; the importing side keeps the
    /// names so a class that lists the trait with arguments can be held to the
    /// trait's arity.
    pub generic_params: Vec<String>,
    pub methods: Vec<HirTraitMethodExport>,
    /// Parent traits, flattened transitively (immediate parent
    /// first). Empty for root traits.
    pub extends: Vec<String>,
}

/// One method slot declared by a stdlib trait — signature
/// only, mirroring `HirFunctionExport` without the FFI / visibility
/// fields (trait members are always public and never carry an
/// FFI symbol of their own; implementing classes do).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirTraitMethodExport {
    pub name: String,
    pub params: Vec<HirTypeRef>,
    pub return_type: HirTypeRef,
    pub throws: Vec<String>,
    /// Full lowered body of the trait's default method (`None` for a
    /// required, signature-only method). It travels whole so a user
    /// compilation can graft it onto a class that `implements` the trait
    /// and omits the method — the cross-crate mirror of the in-unit
    /// `TraitDecl` default graft (`type_def::trait_default`). The body's
    /// `self`-receiver and embedded ids are stdlib-build-relative; the
    /// companion `default_body_refs` records the names so user-side
    /// synthesis can re-map them (see `HirFunctionExport::generic_body`
    /// for the same mechanism on generic class methods). `#[serde(default)]`
    /// only keeps the derive total — the blob is positional bincode, so a
    /// field change is gated by the `CURRENT_SCHEMA_VERSION` bump, not by
    /// this default.
    #[serde(default)]
    pub default_body: Option<crate::HirFunction>,
    /// Name table for the stdlib-relative ids `default_body` references —
    /// the analogue of `HirFunctionExport::generic_body_refs`. `None` (and
    /// empty) whenever `default_body` is `None`. `#[serde(default)]` for the
    /// same reason as `default_body`.
    #[serde(default)]
    pub default_body_refs: Option<GenericBodyRefs>,
}

/// Field of a struct or class, with visibility.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirFieldExport {
    pub name: String,
    pub ty: HirTypeRef,
    pub visibility: Visibility,
}

/// Function signature as exposed to sema / codegen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirFunctionExport {
    /// Axle-visible name (`"println"`, `"File.readAll"`, …).
    pub name: String,
    pub params: Vec<HirTypeRef>,
    /// Source parameter names, index-aligned with `params` (the
    /// receiver slot of an instance method is `"self"`). Lets the LSP
    /// render `sin(x: f64)` instead of `sin(arg0: f64)` on hover /
    /// signature help. `#[serde(default)]` so older `stdlib_meta.bin`
    /// blobs without this field deserialise as "no names" — consumers
    /// then fall back to `naming::synthetic_arg_name`. May be shorter
    /// than `params`; index defensively.
    #[serde(default)]
    pub param_names: Vec<String>,
    pub return_type: HirTypeRef,
    /// Fully-qualified exception names the function declares.
    pub throws: Vec<String>,
    /// `true` for declarations backed by a `#[axle_native]` FFI
    /// symbol. Non-native fns (factories, glue) are compiled into
    /// `stdlib.bc`.
    pub is_native: bool,
    /// `true` for class methods declared `static fn` — no implicit
    /// `self`, no receiver synthesis at the call site. Serialised
    /// with `#[serde(default)]` so older metadata blobs without
    /// this field deserialise as `false` (the existing instance-
    /// method behaviour).
    #[serde(default)]
    pub is_static: bool,
    /// Mangled `extern "C"` symbol — present iff `is_native`.
    pub ffi_symbol: Option<String>,
    /// Explicit LLVM symbol override from a `@link(symbol = "...")`
    /// annotation. When `Some`, user-compilation sema and codegen
    /// emit the symbol verbatim, skipping the usual
    /// `__axle_stdlib_*` mangling. This is the mechanism that lets
    /// stdlib FFI modules declare direct libc / libm bindings
    /// (`malloc`, `read`, `sin`, …) without a Rust wrapper.
    #[serde(default)]
    pub link_symbol: Option<String>,
    pub visibility: Visibility,
    /// Raw `/** … */` doc text recovered from the `.axle` source at
    /// build time. Surfaced by the LSP on hover / completion.
    #[serde(default)]
    pub doc: Option<String>,
    /// Full lowered `HirFunction` (signature **and** body) — present only
    /// for a non-native method of a **generic** stdlib class (`HashMap`,
    /// `ArrayList`, …). The body lets a user compilation monomorphise the
    /// class locally for any `K`/`V`, emitting the instantiated method into
    /// its own module instead of linking a hand-written per-(K, V) factory
    /// symbol out of `stdlib.bc`. `None` for native fns and non-generic
    /// methods (their bodies stay in `stdlib.bc`). `#[serde(default)]` only
    /// keeps the derive total (an export built without this field still
    /// constructs); it is not a wire-compat mechanism — the blob is bincode
    /// (positional, not self-describing), so any field change is gated by
    /// the `CURRENT_SCHEMA_VERSION` bump that makes `decode_checked` reject
    /// an older blob outright rather than default this field.
    #[serde(default)]
    pub generic_body: Option<crate::HirFunction>,
    /// Names of the ids that `generic_body` references, relative to the
    /// stdlib build program. A serialised `HirType::User(TypeId)` /
    /// `HirCallTarget::{Constructor,Method,Function}(id)` carries only an
    /// opaque index — meaningless in the user program. This table records
    /// the source-level name behind each such id so user-compilation
    /// synthesis can re-map `stdlib_id → user_id` by name. `None` (and
    /// empty) whenever `generic_body` is `None`. `#[serde(default)]` only
    /// keeps the derive total (an export built without this field still
    /// constructs); it is not a wire-compat mechanism — the bincode blob is
    /// positional, so a field change is gated by the `CURRENT_SCHEMA_VERSION`
    /// bump that has `decode_checked` reject an older blob rather than
    /// default this field.
    #[serde(default)]
    pub generic_body_refs: Option<GenericBodyRefs>,
    /// `true` when the method's body hands back a field of its own receiver
    /// (`Exception::getMessage` → `return self.message`), computed at build time
    /// by [`crate::query::borrowed_return::returns_receiver_field`] — the only
    /// compilations that can see the body.
    ///
    /// A user compilation receives such a method **bodiless** and would classify
    /// its `string` result by signature alone: an `is_native` function returning
    /// `String` hands back a fresh malloc'd buffer. True of a shim, false here,
    /// and the difference is a glibc abort — the caller frees the object's own
    /// field. This flag is what separates the two, without asking the consumer to
    /// guess from `is_native`, which means only "no body **here**".
    ///
    /// `#[serde(default)]` only keeps the derive total; the blob is bincode
    /// (positional), so the `CURRENT_SCHEMA_VERSION` bump that introduced this
    /// field is what rejects an older blob rather than defaulting it. The default
    /// (`false`) is the pre-existing signature inference, so a writer that does
    /// not set it changes nothing.
    #[serde(default)]
    pub returns_borrowed_field: bool,
    /// `true` when the build that compiled the body stamped
    /// [`crate::HirFunction::returns_fresh_alloc`]: every return path hands back
    /// an object allocated on that path, so the caller that binds it owns it.
    ///
    /// The consumer receives the method bodiless, so without this bit it cannot
    /// prove the result fresh and registers no release for what `Json::parse`
    /// builds. Which way the default runs: `false` leaks, it never frees twice.
    #[serde(default)]
    pub returns_fresh_alloc: bool,
    /// Whether calling the function may park the caller's task — a native's
    /// `@wait(parks)`, or, for a function with a body, what the stdlib build's
    /// frame-suspension fact found that body reaching.
    ///
    /// The consumer receives the function bodiless, so this is the only way
    /// the fact reaches its E0767 check. The `Returns` default accepts such a
    /// call: it can miss a bad program, never refuse a good one.
    #[serde(default)]
    pub wait: crate::Wait,
}

impl HirFunctionExport {
    /// [`Self::returns_fresh_alloc`] as the stamp it was on the body, for the
    /// bodiless declaration a consumer synthesises from this export.
    pub fn returns_fresh_alloc_stamp(&self) -> Stamped<bool> {
        if self.returns_fresh_alloc {
            Stamped::new(
                true,
                PassId::DropInsertion,
                Reason::EveryReturnPathFreshAlloc,
            )
        } else {
            Stamped::conservative(false)
        }
    }
}

/// Name table for the ids reachable from a [`HirFunctionExport::generic_body`].
///
/// Produced at stdlib build time (where the full type / function tables are
/// available) and consumed at user-compilation synthesis to translate the
/// body's stdlib-relative ids into the user program's ids — by name, the only
/// stable key across the two independent `HirProgram`s.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GenericBodyRefs {
    /// `(stdlib TypeId.0, class/type name)` for every `User`-typed id the
    /// body references — including the owning generic class itself (uniform:
    /// the synthesiser maps that name to the class being synthesised).
    pub types: Vec<(u32, String)>,
    /// `(stdlib FunctionId.0, fn name)` for every free
    /// `HirCallTarget::Function` the body calls — the callee's own HIR name,
    /// which is the bare source spelling rather than a qualified key, so
    /// synthesis resolves it through the same `synthesize` path a bare
    /// imported name takes. A helper only the generic class calls is
    /// therefore named by no user code, and is synthesised against the
    /// stdlib export the name matches.
    pub fns: Vec<(u32, String)>,
    /// `(stdlib StringId.0, literal bytes)` for every `StringLiteral` the
    /// body interns (e.g. a `throw IndexOutOfBoundsException("…")` message).
    /// The id indexes the *stdlib build* string table — meaningless in the
    /// user program — so synthesis re-interns the bytes locally and remaps
    /// the id.
    pub strings: Vec<(u32, String)>,
}

/// Visibility of a class member or a module-level declaration.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Visibility {
    #[default]
    Public,
    /// The source ladder's `pub(derived)`, carried across the blob.
    Derived,
    Private,
}

impl Visibility {
    /// The visibility a member's *name* declares under the language's
    /// convention: a `__`-prefixed **simple** name (past any `Class.` /
    /// `Class::` qualifier) is `Private` — rejected at any call site outside its
    /// own class — otherwise `Public`. This is the single derivation of
    /// method privacy from the name; the `HirFunctionBuilder` calls it once at
    /// build time to stamp `HirFunction::visibility`, so downstream analyses read
    /// the stamped field instead of re-parsing the name.
    pub fn of_member_name(name: &str) -> Self {
        match name.rsplit(['.', ':']).next() {
            Some(simple) if simple.starts_with("__") => Visibility::Private,
            _ => Visibility::Public,
        }
    }
}

/// Shallow reference to an Axle type. Covers every shape that
/// can appear in a function signature, a field type, or a type
/// alias target. Nested structure is preserved but the `User`
/// variant is a plain name — resolution back to a
/// `HirTypeExport` happens lazily via `StdlibMetadata::lookup_type`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HirTypeRef {
    Void,
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Char,
    String,
    /// Reference to a named type by fully-qualified name
    /// (`"std/io::File"`). Loaders resolve against
    /// `StdlibMetadata::lookup_type` on demand.
    User(String),
    /// Heap-allocated owning pointer.
    HeapOwned(Box<HirTypeRef>),
    /// Reference-counted shared pointer.
    HeapShared(Box<HirTypeRef>),
    /// Arena-allocated borrow.
    ArenaRef(Box<HirTypeRef>),
    /// Non-owning borrow (compiler-inferred lifetime).
    Borrow(Box<HirTypeRef>),
    /// Nullable wrapper — `null` is a valid inhabitant.
    Nullable(Box<HirTypeRef>),
    /// Fixed-size or dynamic array.
    Array {
        elem: Box<HirTypeRef>,
        /// `Some(n)` for statically-sized, `None` for dynamic.
        size: Option<u64>,
    },
    /// Positional tuple.
    Tuple(Vec<HirTypeRef>),
    /// Half-open or closed range.
    Range(Box<HirTypeRef>),
    /// Concurrency handle — the one handle type both execution backings
    /// share.
    Future(Box<HirTypeRef>),
    /// Raw pointer: opaque (`None`) or element-typed (`Some(T)`).
    /// Lowers to LLVM opaque `ptr` regardless of `T` — the inner
    /// type is an Axle-side typing constraint only. Used by stdlib
    /// FFI declarations to expose libc / libm signatures.
    Ptr(Option<Box<HirTypeRef>>),
    /// Reference to a generic type parameter declared on the
    /// enclosing class (e.g. `T` in `class ArrayList<T>`). `idx`
    /// is the position in the class's `generic_params` list.
    /// User-compilation sema substitutes this with the concrete
    /// type arg at each instantiation site.
    TypeParam(u32),
    /// A first-class function type — a comparator / callback parameter
    /// such as `cmp : (T, T) => i32`. Its component types round-trip too
    /// (a `TypeParam` inside substitutes per instantiation), so a generic
    /// method taking a function value survives the metadata boundary.
    Function {
        params: Vec<HirTypeRef>,
        return_type: Box<HirTypeRef>,
        is_async: bool,
        is_variadic: bool,
    },
}

/// Prelude — the subset auto-imported into every user file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PreludeSpec {
    /// Free function name → where it comes from.
    #[serde(serialize_with = "serialize_map_sorted")]
    pub free_functions: HashMap<String, QualifiedName>,
    /// Type name → module that declares it.
    #[serde(serialize_with = "serialize_map_sorted")]
    pub types: HashMap<String, String>,
    /// Class name → module path of every "builtin class".
    /// Sema autoloads each entry (no `use` required) and routes
    /// any of its methods whose name matches a `BuiltinId`
    /// through the codegen's typed-variadic dispatch instead of
    /// per-type FFI symbols. Side effect : those builtin names
    /// are hidden from bare-name resolution so the only path to
    /// e.g. `println(x)` is `Console.println(x)`.
    #[serde(default, serialize_with = "serialize_map_sorted")]
    pub builtin_classes: HashMap<String, String>,
}

/// Fully-qualified pointer to a declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualifiedName {
    /// Module path — e.g. `"std/io"`.
    pub module: String,
    /// Symbol name within the module.
    pub name: String,
}

impl QualifiedName {
    pub fn new(module: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            module: module.into(),
            name: name.into(),
        }
    }
}

/// Compiler-lowered intrinsic roles. The sema/codegen phases ask
/// `StdlibMetadata::internal_functions[role]` to find the
/// fully-qualified stdlib symbol backing a language construct
/// (`a + b` on strings → `__string_concat`, …).
///
/// `Ord` (by declaration order) makes the enum a stable sort key for
/// [`serialize_map_sorted`], which canonicalises `internal_functions`'
/// on-disk order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum InternalRole {
    StringConcat,
    StringifyAndConcat,
    ArrayIndexGet,
    ArrayIndexSet,
    RangeExclusive,
    RangeInclusive,
    // Runtime primitives exposed as internal roles so AbiResolver can
    // route them through StdlibMetadata when a custom stdlib overrides them.
    Throw,
    Free,
    ArenaAllocate,
    ArenaReset,
    SharedAllocate,
    SharedFree,
    RefcountInc,
    RefcountDec,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(t: &HirTypeRef) -> HirTypeRef {
        let bytes = bincode::serde::encode_to_vec(t, bincode::config::standard())
            .expect("HirTypeRef encodes");
        let (back, _) = bincode::serde::decode_from_slice(&bytes, bincode::config::standard())
            .expect("HirTypeRef decodes");
        back
    }

    #[test]
    fn test_type_ref_function_round_trips_through_bincode() {
        // A comparator param type `(T, T) => i32` — the inner `TypeParam`
        // must survive so a generic method taking it substitutes per
        // instantiation.
        let cmp = HirTypeRef::Function {
            params: vec![HirTypeRef::TypeParam(0), HirTypeRef::TypeParam(0)],
            return_type: Box::new(HirTypeRef::I32),
            is_async: false,
            is_variadic: false,
        };
        let HirTypeRef::Function {
            params,
            return_type,
            is_async,
            is_variadic,
        } = roundtrip(&cmp)
        else {
            panic!("expected a Function type ref after the round-trip");
        };
        assert_eq!(params.len(), 2);
        assert!(matches!(params[0], HirTypeRef::TypeParam(0)));
        assert!(matches!(params[1], HirTypeRef::TypeParam(0)));
        assert!(matches!(*return_type, HirTypeRef::I32));
        assert!(!is_async);
        assert!(!is_variadic);
    }

    #[test]
    fn test_type_ref_nested_function_in_array_round_trips() {
        // A nested function type (`((T) => i32)[]`) keeps its shape and its
        // inner type-param through the boundary.
        let nested = HirTypeRef::Array {
            elem: Box::new(HirTypeRef::Function {
                params: vec![HirTypeRef::TypeParam(3)],
                return_type: Box::new(HirTypeRef::Bool),
                is_async: false,
                is_variadic: false,
            }),
            size: None,
        };
        let HirTypeRef::Array { elem, size } = roundtrip(&nested) else {
            panic!("expected an Array type ref");
        };
        assert!(size.is_none());
        let HirTypeRef::Function { params, .. } = *elem else {
            panic!("expected the element to be a Function type ref");
        };
        assert!(matches!(params[0], HirTypeRef::TypeParam(3)));
    }
}
