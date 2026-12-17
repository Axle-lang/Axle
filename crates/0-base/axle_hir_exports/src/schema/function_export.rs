//! Function exports and the name table of the ids a carried generic body
//! references.

use serde::{Deserialize, Serialize};

use axle_common::OwnershipKind;
use axle_hir_core::naming::Visibility;
use axle_hir_core::stamp::{PassId, Reason, Stamped};

use super::type_ref::HirTypeRef;
use axle_hir::program::NativeResultClaims;

/// Function signature as exposed to sema / codegen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirFunctionExport {
    /// Axle-visible name (`"println"`, `"File.readAll"`, …).
    pub name: String,
    pub params: Vec<HirTypeRef>,
    /// Source parameter names, index-aligned with `params` (the
    /// receiver slot of an instance method is `"self"`). Lets the LSP
    /// render `sin(x: f64)` instead of `sin(arg0: f64)` on hover /
    /// signature help.
    ///
    /// `#[serde(default)]` so older `stdlib_meta.bin` blobs without this field
    /// deserialise as "no names" — consumers then fall back to
    /// `naming::synthetic_arg_name`. May be shorter than `params`; index
    /// defensively.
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
    /// methods (their bodies stay in `stdlib.bc`).
    ///
    /// `#[serde(default)]` only keeps the derive total (an export built without
    /// this field still constructs); it is not a wire-compat mechanism — the
    /// blob is bincode (positional, not self-describing), so any field change
    /// is gated by the `CURRENT_SCHEMA_VERSION` bump that makes
    /// `decode_checked` reject an older blob outright rather than default this
    /// field.
    #[serde(default)]
    pub generic_body: Option<axle_hir::program::HirFunction>,
    /// Names of the ids that `generic_body` references, relative to the
    /// stdlib build program. A serialised `HirType::User(TypeId)` /
    /// `HirCallTarget::{Constructor,Method,Function}(id)` carries only an
    /// opaque index — meaningless in the user program. This table records
    /// the source-level name behind each such id so user-compilation
    /// synthesis can re-map `stdlib_id → user_id` by name. `None` (and
    /// empty) whenever `generic_body` is `None`.
    ///
    /// `#[serde(default)]` only keeps the derive total (an export built without
    /// this field still constructs); it is not a wire-compat mechanism — the
    /// bincode blob is positional, so a field change is gated by the
    /// `CURRENT_SCHEMA_VERSION` bump that has `decode_checked` reject an older
    /// blob rather than default this field.
    #[serde(default)]
    pub generic_body_refs: Option<GenericBodyRefs>,
    /// `true` when the method's body hands back a field of its own receiver
    /// (`Exception::getMessage` → `return self.message`), computed at build time
    /// by [`axle_hir::query::borrowed_return::returns_receiver_field`] — the only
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
    /// [`axle_hir::program::HirFunction::returns_fresh_alloc`]: every return path hands back
    /// an object allocated on that path, so the caller that binds it owns it.
    ///
    /// The consumer receives the method bodiless, so without this bit it cannot
    /// prove the result fresh and registers no release for what `Json::parse`
    /// builds. Which way the default runs: `false` leaks, it never frees twice.
    #[serde(default)]
    pub returns_fresh_alloc: bool,
    /// What the body does with each parameter past the call, index-aligned
    /// with `params`, as the build that compiled the body derived it
    /// ([`axle_hir_core::verdict::BodyKeep`]). Empty for a function that build saw no body of.
    ///
    /// The consumer receives the method bodiless and would read every
    /// parameter off its declared convention: a method that parks a borrowed
    /// buffer in a field then reads as keeping nothing, and the caller
    /// releases what the object still holds. Which way the default runs: a
    /// missing entry is `Nothing`, the double-free direction, so a writer
    /// that has the body must fill the row.
    #[serde(default)]
    pub kept_params: Vec<axle_hir_core::verdict::BodyKeep>,
    /// The convention each parameter is declared with (`mut`, `own`, or
    /// neither), index-aligned with `params`, the receiver slot included.
    ///
    /// A consumer rebuilds the declaration from this export. Without the
    /// prefixes every parameter comes back borrowed: a caller could not be
    /// told that `readBytes(mut buf)` writes its buffer, nor that a
    /// `mut self` method writes the object it is called on. A missing entry
    /// reads as borrowed.
    #[serde(default)]
    pub param_ownership: Vec<OwnershipKind>,
    /// Whether calling the function may park the caller's task — a native's
    /// `@wait(parks)`, or, for a function with a body, what the stdlib build's
    /// frame-suspension fact found that body reaching.
    ///
    /// The consumer receives the function bodiless, so this is the only way
    /// the fact reaches its E0767 check. The `Returns` default accepts such a
    /// call: it can miss a bad program, never refuse a good one.
    #[serde(default)]
    pub wait: axle_hir_core::verdict::Wait,
    /// The argument position (a method's receiver is `0`) the result is,
    /// whole, on every return path: the `ResultAlias::Input` the build that
    /// compiled the body solved for it. A native's Rust body states nothing
    /// here, so a stdlib method that hands its receiver back is written as an
    /// Axle body ending in `return self`.
    ///
    /// The consumer receives the function bodiless and would read its result
    /// as fresh:`let c = b.addArg(x)` then names the builder twice and
    /// releases it twice, and `return sb.append(x)` leaves `sb` in the frame it
    /// escapes. Which way the default runs: `None` is that fresh reading, so a
    /// writer that does not set it changes nothing.
    #[serde(default)]
    pub returned_argument: Option<usize>,
}

impl HirFunctionExport {
    /// What this export records about the function's result, for the program
    /// door that keeps it ([`axle_hir::program::HirProgram::declare_stdlib_result`]).
    pub fn native_result_claims(&self) -> NativeResultClaims {
        NativeResultClaims {
            returns_receiver_field: self.returns_borrowed_field,
            returned_argument: self.returned_argument,
        }
    }

    /// The convention parameter `index` is declared with, borrowed where the
    /// row carries no entry.
    pub fn ownership_of_param(&self, index: usize) -> OwnershipKind {
        self.param_ownership.get(index).copied().unwrap_or_default()
    }

    /// What the body does with parameter `index`, `Nothing` where the row
    /// carries no entry.
    pub fn kept_param(&self, index: usize) -> axle_hir_core::verdict::BodyKeep {
        self.kept_params.get(index).copied().unwrap_or_default()
    }

    /// [`Self::returns_fresh_alloc`] as the stamp it was on the body, for the
    /// bodiless declaration a consumer synthesises from this export.
    ///
    /// The export carries one bit, not the provenance, and the layout stays so.
    /// The rebuild is exact because a `true` stamp has one origin —
    /// `drop_insertion` over a body's return paths, the pair written here — and
    /// every other origin is the conservative `false`. A second writer of `true`
    /// would make this credit the wrong pass.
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
