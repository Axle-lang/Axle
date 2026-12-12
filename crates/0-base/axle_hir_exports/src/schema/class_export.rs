//! Class and trait exports, including the abstract instances a generic class's
//! carried bodies name.

use serde::{Deserialize, Serialize};

use axle_common::OwnershipKind;
use axle_hir_core::naming::Visibility;

use super::function_export::GenericBodyRefs;
use super::type_ref::HirTypeRef;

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
    /// **names** for the reason
    /// [`super::function_export::HirFunctionExport::throws`] is: a stdlib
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
    /// What the constructor's body does with each argument past the call,
    /// index-aligned with `ctor_params` (no receiver). It shares the reason
    /// and the default of
    /// [`super::function_export::HirFunctionExport::kept_params`], and is
    /// carried here because a constructor is not one of the module's function
    /// exports.
    #[serde(default)]
    pub ctor_kept_params: Vec<axle_hir_core::verdict::BodyKeep>,
    /// The convention each constructor argument is declared with,
    /// index-aligned with `ctor_params` (no receiver); see
    /// [`super::function_export::HirFunctionExport::param_ownership`].
    #[serde(default)]
    pub ctor_param_ownership: Vec<OwnershipKind>,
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
    /// so the slots shift.
    ///
    /// Synthesis re-maps each `MethodId` by matching this slot→name table
    /// against the user method table
    /// (`generic_template::remap_template_method_slots`). Empty for non-generic
    /// classes (their bodies link externally, no remap needed).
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
    /// [`axle_hir::program::HirTypeDef::Exception`] on the lowered side, the AST's own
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
    /// Whether a non-generic class declares its own `drop()`, compiled into
    /// `stdlib.bc` as `Class::__dtor`. User-compilation sema binds it as the
    /// class's destructor rather than synthesising one from the exported
    /// fields: the body decides what is released (a descriptor, a buffer), and
    /// only the declaration knows.
    ///
    /// `#[serde(default)]` keeps the derive total; it is not a
    /// wire-compatibility mechanism (see the schema-version note above).
    #[serde(default)]
    pub has_destructor: bool,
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
    /// [`HirTypeRef::TypeParam`] and an earlier entry by its `name`.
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
    /// The convention the contract declares for its receiver, `None` for a
    /// contract with no receiver.
    #[serde(default)]
    pub receiver: Option<OwnershipKind>,
    pub params: Vec<HirTypeRef>,
    /// The convention each value parameter is declared with, index-aligned
    /// with `params`. An implementer is held to it, so a contract rebuilt
    /// without it would refuse the class that honours the real one.
    #[serde(default)]
    pub param_ownership: Vec<OwnershipKind>,
    pub return_type: HirTypeRef,
    pub throws: Vec<String>,
    /// Full lowered body of the trait's default method (`None` for a
    /// required, signature-only method). It travels whole so a user
    /// compilation can graft it onto a class that `implements` the trait
    /// and omits the method — the cross-crate mirror of the in-unit
    /// `TraitDecl` default graft (`type_def::trait_default`).
    ///
    /// The body's `self`-receiver and embedded ids are stdlib-build-relative;
    /// the companion `default_body_refs` records the names so user-side
    /// synthesis can re-map them (see
    /// [`super::function_export::HirFunctionExport::generic_body`] for the same
    /// mechanism on generic class methods).
    ///
    /// `#[serde(default)]` only keeps the derive total — the blob is positional
    /// bincode, so a field change is gated by the `CURRENT_SCHEMA_VERSION`
    /// bump, not by this default.
    #[serde(default)]
    pub default_body: Option<axle_hir::program::HirFunction>,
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
