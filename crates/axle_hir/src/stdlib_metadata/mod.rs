//! Serializable stdlib metadata — the payload of `stdlib_meta.bin`.
//!
//! Produced by the stdlib's build pipeline and embedded verbatim in
//! `axle.exe` via `include_bytes!`. Sema reads it once at process
//! start (through a `OnceLock`) to populate the prelude and expose
//! stdlib symbols to user code without ever re-parsing an `.axle`
//! file.
//!
//! Design rules:
//!
//! - Every type in this module implements `Serialize + Deserialize`
//!   via serde so a single [`StdlibMetadata::encode`] /
//!   [`StdlibMetadata::decode`] round-trips the whole graph through
//!   bincode 2's serde adapter.
//! - HIR types are mirrored as **shallow export structs** rather
//!   than re-using the full `HirType` / `HirFunction` types — the
//!   latter hold `Box<Self>` / `Vec<HirStmt>` trees that aren't
//!   meant to leave the compile session. [`HirTypeRef`] covers the
//!   shallow subset that user programs actually observe at link
//!   time.
//! - `schema_version` is a monotonic integer. Bumping it invalidates
//!   every previously built `stdlib_meta.bin`. The loader compares
//!   against [`CURRENT_SCHEMA_VERSION`] and refuses mismatches
//!   loudly: a `axle.exe` with stale metadata is broken by
//!   construction.
//!
//! Internal split:
//! - this file: lookups + `empty()` constructor + tests.
//! - [`types`][]: every serializable data shape.
//! - [`defaults`][]: [`StdlibMetadata::with_defaults`].

mod defaults;
mod types;

pub use types::*;

use std::collections::HashMap;
use std::sync::OnceLock;

/// Short user-facing aliases for nested stdlib module paths. The
/// on-disk layout keeps thematic folders (`std/numeric/math`); the
/// surface exposes the short spelling too (`use std::math;`). Both
/// resolve to the same module — the alias never moves a file and
/// never changes a mangled symbol (mangling keys on the stem alone).
pub const MODULE_PATH_ALIASES: &[(&str, &str)] = &[
    ("std/math", "std/numeric/math"),
    ("std/random", "std/numeric/random"),
    ("std/process", "std/system/process"),
    ("std/env", "std/system/env"),
    ("std/sysinfo", "std/system/sysinfo"),
    ("std/cli", "std/system/cli"),
    ("std/log", "std/system/log"),
    ("std/regex", "std/text/regex"),
    ("std/boxing", "std/text/boxing"),
    ("std/util", "std/core/util"),
    ("std/path", "std/io/path"),
];

/// Resolve a written module path through [`MODULE_PATH_ALIASES`] —
/// the canonical (on-disk) path when the spelling is an alias, the
/// input unchanged otherwise.
pub fn canonical_module_path(path: &str) -> &str {
    MODULE_PATH_ALIASES
        .iter()
        .find(|(alias, _)| *alias == path)
        .map(|(_, canonical)| *canonical)
        .unwrap_or(path)
}

impl StdlibMetadata {
    /// Build an empty metadata blob stamped with the current
    /// schema version. Used as the "no stdlib loaded" fallback
    /// during tests and when the build-time pipeline isn't wired
    /// yet.
    pub fn empty() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            modules: Vec::new(),
            prelude: PreludeSpec::default(),
            internal_functions: HashMap::new(),
            class_index: OnceLock::new(),
        }
    }

    /// Serialize through bincode 2's serde adapter using the standard
    /// (varint) config. The single source of truth for the wire format
    /// — build scripts and consumers MUST go through this pair.
    pub fn encode(&self) -> Result<Vec<u8>, bincode::error::EncodeError> {
        bincode::serde::encode_to_vec(self, bincode::config::standard())
    }

    /// Deserialize a blob produced by [`Self::encode`]. Returns the
    /// reconstructed value, discarding the trailing byte count.
    pub fn decode(bytes: &[u8]) -> Result<Self, bincode::error::DecodeError> {
        bincode::serde::decode_from_slice(bytes, bincode::config::standard()).map(|(v, _)| v)
    }

    /// Locate a function by its fully-qualified name. Returns
    /// `None` if either the module or the function is missing.
    pub fn lookup_function(&self, module: &str, name: &str) -> Option<&HirFunctionExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.functions.iter().find(|f| f.name == name)
    }

    /// Locate a user type by module + name.
    pub fn lookup_type(&self, module: &str, name: &str) -> Option<&HirTypeExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.types.iter().find(|t| t.name == name)
    }

    /// Locate a class by module + name.
    pub fn lookup_class(&self, module: &str, name: &str) -> Option<&HirClassExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.classes.iter().find(|c| c.name == name)
    }

    /// Locate an interface by module + name. Used by user-compilation
    /// sema to validate `class X implements Y` against the stdlib
    /// declaration and to type-check arguments of functions taking
    /// an interface receiver.
    pub fn lookup_interface(&self, module: &str, name: &str) -> Option<&HirInterfaceExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.interfaces.iter().find(|i| i.name == name)
    }

    /// Walk every module looking for an interface matching `name`.
    /// Same shadowing rule as [`Self::find_class_any_module`] —
    /// first match wins. Linear scan; interfaces are far rarer than
    /// classes so the per-module index built for classes isn't
    /// worth replicating here.
    pub fn find_interface_any_module(&self, name: &str) -> Option<(&str, &HirInterfaceExport)> {
        for m in &self.modules {
            if let Some(i) = m.hir.interfaces.iter().find(|i| i.name == name) {
                return Some((m.path.as_str(), i));
            }
        }
        None
    }

    /// Walk every module looking for an `enum` type export matching
    /// `name`. Same first-match shadowing as the class/interface
    /// lookups; enums are rare, so a linear scan suffices.
    pub fn find_enum_any_module(&self, name: &str) -> Option<(&str, &HirTypeExport)> {
        for m in &self.modules {
            if let Some(t) = m
                .hir
                .types
                .iter()
                .find(|t| t.name == name && matches!(t.kind, HirTypeExportKind::Enum { .. }))
            {
                return Some((m.path.as_str(), t));
            }
        }
        None
    }

    /// `true` if `name` is auto-visible in every user file without an
    /// explicit `use` (entry in `[types]` or `[builtin_classes]`).
    pub fn is_prelude_auto_visible(&self, name: &str) -> bool {
        self.prelude.types.contains_key(name) || self.prelude.builtin_classes.contains_key(name)
    }

    /// Walk every module looking for a class matching `name`, and
    /// return the first match plus the module path. Used by sema
    /// for unqualified type references after an `import { Foo }` —
    /// import doesn't carry the module of each symbol, and we'd
    /// rather not reject the import vs a user type with the same
    /// name at parse time.
    pub fn find_class_any_module(&self, name: &str) -> Option<(&str, &HirClassExport)> {
        let idx = self.class_index.get_or_init(|| {
            let mut map =
                HashMap::with_capacity(self.modules.iter().map(|m| m.hir.classes.len()).sum());
            // Walk in module order so the *first* class with a
            // given name wins — same shadowing behaviour the
            // legacy linear scan had.
            for (mi, m) in self.modules.iter().enumerate() {
                for (ci, c) in m.hir.classes.iter().enumerate() {
                    map.entry(c.name.clone()).or_insert((mi, ci));
                }
            }
            map
        });
        let (mi, ci) = *idx.get(name)?;
        let m = self.modules.get(mi)?;
        let c = m.hir.classes.get(ci)?;
        Some((m.path.as_str(), c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> StdlibMetadata {
        let mut m = StdlibMetadata::empty();
        m.modules.push(StdlibModule {
            path: "std/io".to_string(),
            hir: HirModuleExport {
                types: vec![HirTypeExport {
                    name: "File".into(),
                    kind: HirTypeExportKind::Opaque,
                    doc: None,
                }],
                functions: vec![HirFunctionExport {
                    name: "println".into(),
                    params: vec![HirTypeRef::String],
                    return_type: HirTypeRef::Void,
                    throws: vec![],
                    is_native: true,
                    is_static: false,
                    ffi_symbol: Some("__axle_stdlib_io_println".into()),
                    link_name: None,
                    visibility: Visibility::Public,
                    doc: None,
                }],
                classes: vec![],
                interfaces: vec![HirInterfaceExport {
                    name: "Runnable".into(),
                    methods: vec![HirInterfaceMethodExport {
                        name: "run".into(),
                        params: vec![],
                        return_type: HirTypeRef::Void,
                        throws: vec![],
                    }],
                    extends: vec![],
                }],
            },
        });
        m.prelude
            .free_functions
            .insert("println".into(), QualifiedName::new("std/io", "println"));
        m.internal_functions.insert(
            InternalRole::StringConcat,
            QualifiedName::new("std/io", "__string_concat"),
        );
        m
    }

    #[test]
    fn empty_metadata_has_current_schema() {
        let m = StdlibMetadata::empty();
        assert_eq!(m.schema_version, CURRENT_SCHEMA_VERSION);
        assert!(m.modules.is_empty());
        assert!(m.prelude.free_functions.is_empty());
    }

    #[test]
    fn roundtrips_through_bincode() {
        let original = fixture();
        let bytes = original.encode().expect("serialize");
        let restored = StdlibMetadata::decode(&bytes).expect("deserialize");
        assert_eq!(restored.modules.len(), 1);
        assert_eq!(restored.modules[0].path, "std/io");
        assert_eq!(
            restored.prelude.free_functions.get("println").unwrap().name,
            "println"
        );
    }

    #[test]
    fn roundtrip_preserves_interfaces() {
        let original = fixture();
        let bytes = original.encode().expect("serialize");
        let restored = StdlibMetadata::decode(&bytes).expect("deserialize");
        let runnable = restored
            .lookup_interface("std/io", "Runnable")
            .expect("Runnable survives roundtrip");
        assert_eq!(runnable.methods.len(), 1);
        assert_eq!(runnable.methods[0].name, "run");
    }

    #[test]
    fn find_interface_any_module_walks_modules() {
        let m = fixture();
        let (path, iface) = m
            .find_interface_any_module("Runnable")
            .expect("Runnable found across modules");
        assert_eq!(path, "std/io");
        assert_eq!(iface.name, "Runnable");
        assert!(m.find_interface_any_module("Ghost").is_none());
    }

    #[test]
    fn lookup_function_finds_known_symbol() {
        let m = fixture();
        let f = m.lookup_function("std/io", "println").expect("println");
        assert_eq!(f.ffi_symbol.as_deref(), Some("__axle_stdlib_io_println"));
        assert!(f.is_native);
    }

    #[test]
    fn lookup_function_misses_return_none() {
        let m = fixture();
        assert!(m.lookup_function("std/io", "ghost").is_none());
        assert!(m.lookup_function("std/ghost", "println").is_none());
    }

    #[test]
    fn lookup_type_finds_opaque_file() {
        let m = fixture();
        let t = m.lookup_type("std/io", "File").expect("File");
        assert!(matches!(t.kind, HirTypeExportKind::Opaque));
    }

    /// `find_class_any_module` must agree with the linear scan
    /// (which it now caches). Two modules, each declaring a class —
    /// the lookup picks the first one (shadowing semantics
    /// preserved) and returns `None` for missing names.
    #[test]
    fn find_class_any_module_uses_cached_index() {
        let mut m = StdlibMetadata::empty();
        m.modules.push(StdlibModule {
            path: "std/io".into(),
            hir: HirModuleExport {
                types: vec![],
                functions: vec![],
                classes: vec![HirClassExport {
                    name: "File".into(),
                    fields: vec![],
                    methods: vec![],
                    extends: vec![],
                    implements: vec![],
                    ctor_params: vec![],
                    generic_params: vec![],
                    method_docs: vec![],
                    doc: None,
                }],
                interfaces: vec![],
            },
        });
        m.modules.push(StdlibModule {
            path: "std/net".into(),
            hir: HirModuleExport {
                types: vec![],
                functions: vec![],
                classes: vec![HirClassExport {
                    name: "Socket".into(),
                    fields: vec![],
                    methods: vec![],
                    extends: vec![],
                    implements: vec![],
                    ctor_params: vec![],
                    generic_params: vec![],
                    method_docs: vec![],
                    doc: None,
                }],
                interfaces: vec![],
            },
        });

        // Hits the cold path (cache miss → build the index).
        let (path, class) = m.find_class_any_module("Socket").expect("Socket present");
        assert_eq!(path, "std/net");
        assert_eq!(class.name, "Socket");

        // Hits the warm path (cache populated).
        let (path2, class2) = m.find_class_any_module("File").expect("File present");
        assert_eq!(path2, "std/io");
        assert_eq!(class2.name, "File");

        // Miss returns None and doesn't panic.
        assert!(m.find_class_any_module("Ghost").is_none());
    }

    #[test]
    fn internal_roles_are_hashable_as_map_keys() {
        let m = fixture();
        let qn = m
            .internal_functions
            .get(&InternalRole::StringConcat)
            .unwrap();
        assert_eq!(qn.module, "std/io");
        assert_eq!(qn.name, "__string_concat");
    }
}
