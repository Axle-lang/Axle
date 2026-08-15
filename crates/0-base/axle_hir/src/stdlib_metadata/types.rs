//! Shape definitions for the on-disk stdlib metadata blob.
//!
//! Pure data — no logic. Every type round-trips through bincode via
//! the derived serde impls. Methods on [`StdlibMetadata`] live in
//! [`super`] (lookups + builders / defaults).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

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
/// v15: the `Shared<T>` closure-capture co-ownership work grew the
/// serialized HIR — `HirStmtKind::DropClosureEnv` gained `field_tys` /
/// `owned_fields` and the new `OwnedEnvField` type — a bincode
/// (non-self-describing) layout change no `#[serde(default)]` can rescue,
/// so a pre-existing v14 blob must be rejected, not silently mis-decoded.
///
/// v16 added serialized HIR fields —
/// `HirFunction::returns_fresh_alloc`, `LoadAbiAttrs::dereferenceable`, and
/// `ParamAbiAttrs::{readonly, nocapture}`. Even though the `size_of`
/// snapshot is unchanged (they pack into padding), bincode reads fields
/// positionally, so the extra bytes shift the wire format — a stale v15
/// blob must be rejected, not read short.
///
/// v17: the `writeonly` out-param analysis added `ParamAbiAttrs::writeonly`.
/// Same story as v16 — one more positional bool on the serialized parameter
/// shifts the bincode wire format, so a stale v16 blob must be rejected.
///
/// v18: loop bounds-check hoisting added `HirForOfStmt::bounds_prechecks` and
/// `HirWhileStmt::bounds_prechecks` (`Vec<HirBoundsPrecheck { receiver, bound }>`).
/// Extra positional fields on the serialized loop statements shift the bincode
/// wire format, so a stale v17 blob must be rejected — never read short (which
/// would mis-decode a loop body and, via a dropped precheck, un-guard an
/// index).
///
/// v19: the `Shared<T>` borrows/consumes calling convention added
/// `HirParameter::rc_convention` (`ParamRcConvention`). One more positional
/// field on the serialized parameter shape (reached through a class's
/// `default_body` / `generic_body` `HirFunction`) shifts the bincode wire
/// format, so a stale v18 blob must be rejected — never read short.
///
/// v20: method privacy became a stamped HIR field — `HirFunction::visibility`
/// (`Visibility`), materialised from the `__`-name convention at build time so
/// analyses read it instead of re-parsing the name. One more positional field
/// on the serialized `HirFunction` (a carried `default_body` / `generic_body`)
/// shifts the bincode wire format, so a stale v19 blob must be rejected — never
/// read short (which would mis-decode a carried body and, via a dropped
/// `visibility`, silently flip a private stdlib method to public).
///
/// v22: `HirFunction::nonneg_locals` — the proven-non-negative local set,
/// stamped by `index_signedness` and read by the three passes that used to
/// rebuild it. Like `accessor` (v21) it is `#[serde(skip)]`, so the *wire*
/// format is unchanged; the bump follows v21's precedent because the canary in
/// `axle_stdlib`'s `ffi_symbols` suite watches `size_of` — a deliberately
/// conservative proxy that cannot tell a skipped field from a carried one, and
/// a version bump costs a rebuild where a missed one costs a mis-decode.
///
/// v23: the length-source stamp added four serialized HIR fields —
/// `HirIndexExpr::len_source`, `HirLValue::Index`'s `len_source`,
/// `HirArrayLen::len_source` and `HirBoundsPrecheck::len_source`. Each carries
/// `#[serde(default)]`, which is **not** a wire-compatibility mechanism here:
/// bincode is positional and not self-describing, so it never learns a field
/// was absent — it reads the next bytes as the new field and every field after
/// it shifts. `serde(default)` only supplies a value when the *format* reports
/// the field missing, which a self-describing format does and bincode cannot.
/// A stale v22 blob must therefore be rejected outright rather than
/// mis-decoded, and mis-decoding here is the expensive kind: `len_source` is
/// what tells codegen whether an access has a length at all, so a shifted read
/// turns a guarded index into an unguarded one.
///
/// v24 covers **two** changes to the serialized shape, and both have to be
/// named or the next reader concludes the untouched one is wire-compatible:
///
///   * the loop trip-count stamp added `HirLoopMeta::trip_count`
///     (`HirTripCount`), reached through every serialized `While` / `DoWhile` /
///     `ForLoop` / `ForOf` payload. It carries `#[serde(default)]` for spelling
///     consistency with its siblings, which — exactly as v23 spells out — is
///     not a wire-compatibility mechanism under bincode: the extra positional
///     field shifts every byte after it;
///   * `VectorOp` gained `EqMovemask`, and it was inserted *between*
///     `Movemask` and `Extract` rather than appended. bincode writes an enum's
///     variant **index**, so `Extract` and `Insert` are renumbered: a stale
///     blob's `Extract` reads back as `Insert`, silently, on a node whose
///     lowering is a different LLVM instruction. Placement inside the enum is
///     therefore as much a schema change as a new field is.
///
/// Either one alone makes a v23 blob something to reject rather than read
/// short.
///
/// v25: `HirFunction::returns_fresh_alloc` became a
/// [`crate::Stamped<bool>`](crate::Stamped) — the value plus the pass and rule
/// that concluded it. Where a bare `bool` was one byte, the stamp writes three,
/// so every field after it on a serialized `HirFunction` (reached through a
/// carried `default_body` / `generic_body`) shifts. The mis-decode this rejects
/// is the expensive kind: the flag is what stamps return-position `noalias`, and
/// a byte read out of position can assert uniqueness of a pointer that aliases
/// the caller's own storage.
///
/// The same change added several HIR fields that are **not** part of the wire
/// format and so do not, by themselves, motivate this bump —
/// `HirArithBinary::div`, `HirAllocation::ctor` and the three per-call-site
/// facts on `CallEffect` all carry `#[serde(skip)]`, because each is a
/// conclusion drawn against one compilation's node numbering and a serialized
/// template body is monomorphised into a numbering that conclusion was never
/// made against.
/// v26: `HirFunction::self_abi` — how the receiver crosses the ABI, written by
/// the pass that gives a function a receiver instead of recovered downstream
/// from the spelling of its name. One byte inserted between `params` and
/// `return_type`, so every field after it on a serialized `HirFunction` shifts
/// and a v25 blob must be rejected rather than read one position out. The
/// mis-decode this closes is an ABI one: a receiver shape read out of position
/// decides whether a function's LLVM signature carries the `self` pointer at
/// all, and a declaration whose parameter count disagrees with its call sites
/// does not survive verification.
///
/// The same change added carriers that are **not** part of the wire format and
/// so do not, by themselves, motivate this bump — the `unwind` edge on
/// `HirAllocation` / `HirArenaAllocation` / `HirAwait` / `HirAwaitTimeout`
/// carries `#[serde(skip)]` (a cleanup list names one frame's owned locals in
/// one build), and `HirTypeDef` is not serialized at all, so the `ClassFacts`
/// group on its `Class` variant reaches no blob.
///
/// v27: `HirClassExport::is_exception` — which of the two type circuits the
/// declaration belongs to, `Class` or `Exception`. `HirTypeDef` itself is not
/// serialized, so the variant chosen at the declaration could not cross the
/// crate boundary and the user-compilation side re-derived it from a hardcoded
/// list of class *names*. The flag carries the fact instead, and the lists are
/// gone. One byte appended to a class entry, so every export after it in a
/// module shifts and a v26 blob must be rejected rather than read one position
/// out. The mis-decode this closes is a layout one: throwability decides
/// whether the RTTI tag sits in the leading or the trailing slot, i.e. whether
/// `message` is physical field 0 — and the throw path loads it with a bare load
/// that would otherwise read the type tag as a string pointer.
/// v28: `HirFunctionExport::returns_borrowed_field` — whether the method's body
/// returns a field of its own receiver. The consumer sees stdlib and runtime
/// methods bodiless, so it classified a `string` result by signature
/// (`is_native` + returns `String` ⇒ a shim's fresh buffer). That reading frees
/// `Exception::getMessage`'s result, which is the exception's own `message`
/// field: a glibc abort, previously reachable only when the caller *bound* the
/// result. One byte appended per function entry, so every export after it shifts
/// and a v27 blob must be rejected rather than read one position out.
/// v29 adds `HirCastExpr::narrowing_fit`, the witness that a narrowing cast
/// keeps its operand's value. It is `#[serde(default)]`, so a v28 blob decodes
/// into the `Unknown` default and would merely lose the `nsw` on the stdlib's own
/// truncations — but the field sits inside `HirExprKind`, whose bincode layout is
/// positional, so a stale blob is read one position out. Rejecting it is the
/// cheaper failure: a version bump costs a rebuild where a missed one costs a
/// mis-decode.
/// v30 widens that same `narrowing_fit` from a bare enum to a
/// [`Stamped`](crate::stamp::Stamped), so the witness carries which pass proved
/// it and under which premise — the two writers prove it from different
/// premises and must not clear each other. Two bytes appended inside a
/// positionally-encoded `HirExprKind`, so a v29 blob is read one position out
/// from that point on and is rejected for the same reason v29 rejected v28.
/// v31 adds [`crate::HirFunction::upsert_role`], the part a method declared it
/// plays in its container's lookup-then-update. It rides inside the
/// `generic_body` a generic stdlib class carries, and `HirFunction` is encoded
/// positionally like everything else here — so a v30 blob is read one position
/// out from that field on, and is rejected rather than mis-decoded.
/// v32 adds [`HirClassExport::is_checked`], the `@checked` marker that replaced
/// the compiler's built-in list of checked-exception names. One byte appended
/// inside a positionally-encoded class entry, so every export after it in a
/// module shifts and a v31 blob must be rejected rather than read one position
/// out.
/// v33 adds [`HirTraitExport::is_resource`], the `@resource` marker that
/// replaced the compiler's knowledge of the `Closeable` trait's name. One byte
/// appended inside a positionally-encoded trait entry, so a v32 blob is read
/// one position out from there on and is rejected instead.
pub const CURRENT_SCHEMA_VERSION: u32 = 33;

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
    ///
    /// Serialized key-sorted (`serialize_map_sorted`) so the blob bytes are
    /// deterministic regardless of the map's per-instance hash seed — a
    /// prerequisite of the `stdlib_meta.bin` roundtrip-stability invariant.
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
///
/// Variant order is part of the bincode wire format (tags are
/// positional). Appending a variant or reordering is a breaking schema
/// change — bump [`CURRENT_SCHEMA_VERSION`] so `decode_checked` rejects
/// blobs built before the change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HirTypeExportKind {
    /// Struct with named fields.
    Struct { fields: Vec<(String, HirTypeRef)> },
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
    /// Which type circuit the declaration belongs to: `true` for an
    /// `exception`, `false` for a `class`. Written from the keyword —
    /// [`crate::HirTypeDef::Exception`] on the lowered side, `is_exception`
    /// on the AST side — and read back by synthesis to rebuild the same
    /// variant on the user-compilation side.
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
    /// Whether the class declared `@checked` — a **checked** exception root,
    /// whose every thrower must declare it even on the lenient stdlib path.
    ///
    /// Travels for the same reason `is_exception` does: the marker is written
    /// in the `.axle` source and the consumer never sees that source. It used
    /// to be a nine-name list inside the compiler, which no library could add
    /// to and a rename could silently empty.
    ///
    /// Only roots carry it; a subclass is checked through its `base` chain.
    #[serde(default)]
    pub is_checked: bool,
}

/// A trait declared in a stdlib module — exposes the method
/// signatures sema needs to validate `class X implements Y` and to
/// type-check arguments to functions taking the trait
/// (`ThreadPoolExecutor.execute(Runnable)`).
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
    pub methods: Vec<HirTraitMethodExport>,
    /// Parent traits, flattened transitively (immediate parent
    /// first). Empty for root traits.
    pub extends: Vec<String>,
    /// Whether the trait declared `@resource` — its implementers own something
    /// that must be released. Travels because the consumer never sees the
    /// `.axle` source that declared it, and because the alternative was the
    /// compiler knowing the trait's name.
    #[serde(default)]
    pub is_resource: bool,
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
    /// Explicit LLVM symbol override from a `@link_name("...")`
    /// annotation. When `Some`, user-compilation sema and codegen
    /// emit the symbol verbatim, skipping the usual
    /// `__axle_stdlib_*` mangling. This is the mechanism that lets
    /// stdlib FFI modules declare direct libc / libm bindings
    /// (`malloc`, `read`, `sin`, …) without a Rust wrapper.
    #[serde(default)]
    pub link_name: Option<String>,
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
    /// `(stdlib FunctionId.0, fully-qualified fn name)` for every free
    /// `HirCallTarget::Function` the body calls. Empty for the current
    /// collections (they call only their own methods + compiler builtins),
    /// carried for robustness.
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
    Protected,
    Private,
}

impl Visibility {
    /// The visibility a member's *name* declares under the language's
    /// convention: a `__`-prefixed **simple** name (past any `Class.` /
    /// `Class::` qualifier) is `Private` — rejected at any call site outside its
    /// own class (E0519) — otherwise `Public`. This is the single derivation of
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
///
/// Variant order is part of the bincode wire format (tags are
/// positional). Appending a variant or reordering is a breaking schema
/// change — bump [`CURRENT_SCHEMA_VERSION`] so `decode_checked` rejects
/// blobs built before the change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HirTypeRef {
    Void,
    Bool,
    I8,
    I16,
    I32,
    I64,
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
    /// Async value.
    Task(Box<HirTypeRef>),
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
    ///
    /// Serialized key-sorted (`serialize_map_sorted`) for deterministic blob
    /// bytes — see [`serialize_map_sorted`].
    #[serde(serialize_with = "serialize_map_sorted")]
    pub free_functions: HashMap<String, QualifiedName>,
    /// Type name → module that declares it.
    ///
    /// Serialized key-sorted (`serialize_map_sorted`) for deterministic blob
    /// bytes — see [`serialize_map_sorted`].
    #[serde(serialize_with = "serialize_map_sorted")]
    pub types: HashMap<String, String>,
    /// Class name → module path of every "builtin class".
    /// Sema autoloads each entry (no `use` required) and routes
    /// any of its methods whose name matches a `BuiltinId`
    /// through the codegen's typed-variadic dispatch instead of
    /// per-type FFI symbols. Side effect : those builtin names
    /// are hidden from bare-name resolution so the only path to
    /// e.g. `println(x)` is `Console.println(x)`.
    ///
    /// Serialized key-sorted (`serialize_map_sorted`) for deterministic blob
    /// bytes — see [`serialize_map_sorted`].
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
/// Variant order is part of the bincode wire format (tags are
/// positional). Appending a variant or reordering is a breaking schema
/// change — bump [`CURRENT_SCHEMA_VERSION`] so `decode_checked` rejects
/// blobs built before the change.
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
