//! The blob container: the metadata root, its modules, the prelude and the
//! compiler-lowered intrinsic roles.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::exports::HirModuleExport;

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
    pub(in crate::stdlib_metadata) class_index: OnceLock<HashMap<String, (usize, usize)>>,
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
