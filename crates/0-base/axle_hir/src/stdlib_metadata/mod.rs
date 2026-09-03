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
//!   every previously built `stdlib_meta.bin`. [`StdlibMetadata::decode_checked`]
//!   compares it against [`CURRENT_SCHEMA_VERSION`] and refuses a
//!   mismatch loudly with [`MetaDecodeError::SchemaMismatch`]: a
//!   `axle.exe` with stale metadata is broken by construction. The
//!   loaders ([`axle_cli`], [`axle_lsp`]) go through `decode_checked`;
//!   plain [`StdlibMetadata::decode`] accepts any schema for tooling
//!   that inspects an older blob deliberately.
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

/// Failure modes of [`StdlibMetadata::decode_checked`].
///
/// Separates a raw bincode error (truncated / corrupt bytes) from a
/// schema-version mismatch (a structurally-valid blob built by a
/// different compiler version) so a loader can word the two cases
/// differently — both reduce to "binary corrupt — reinstall", but the
/// schema case is the one the build-vs-embed asymmetry produces.
#[derive(Debug)]
pub enum MetaDecodeError {
    /// The bytes did not decode as a `StdlibMetadata` record.
    Bincode(bincode::error::DecodeError),
    /// The blob decoded but carries a schema the running compiler does
    /// not understand. `found` is the blob's version, `expected` is
    /// [`CURRENT_SCHEMA_VERSION`].
    SchemaMismatch { found: u32, expected: u32 },
}

impl std::fmt::Display for MetaDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bincode(e) => write!(f, "stdlib metadata failed to decode: {e}"),
            Self::SchemaMismatch { found, expected } => write!(
                f,
                "stdlib metadata schema version {found} does not match the \
                 compiler's expected version {expected}"
            ),
        }
    }
}

impl std::error::Error for MetaDecodeError {}

/// What kind of declaration a stdlib module holds under a name.
///
/// Only the kinds a *type reference* can resolve to: a free function is
/// reached by call, never by this question.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StdlibKind {
    /// A `class` — synthesised as a `HeapOwned(User(id))` reference type.
    Class,
    /// A `trait` — a contract, not an allocation.
    Trait,
    /// A `struct`, `enum` or `type` alias.
    Type,
}

/// Does `module` declare `name` in any of the four namespaces a `use` leaf can
/// land in? Asked as one question because the syntax asks it as one: nothing
/// in `use std::io::File;` says whether `File` is a class, a type, a trait or
/// a function, and the import binds the name either way.
fn exports_named(module: &StdlibModule, name: &str) -> bool {
    module.hir.functions.iter().any(|f| f.name == name)
        || module.hir.classes.iter().any(|c| c.name == name)
        || module.hir.types.iter().any(|t| t.name == name)
        || module.hir.traits.iter().any(|t| t.name == name)
}

impl StdlibMetadata {
    /// Resolve a written module path to the on-disk one, so a short spelling
    /// (`use std::math;`) reaches a module the layout files thematically
    /// (`std/numeric/math`).
    ///
    /// **Derived from the module list, not from a table of pairs.** One rule
    /// covers every short spelling — a module is reachable by its last segment
    /// under its own root — and a rule has no gap for a new module to fall
    /// into. A written-out table does: the module ships with no short spelling
    /// until someone remembers to add a line, and nothing says one is missing.
    ///
    /// Answers the input unchanged when it already names a module, when nothing
    /// matches, or when **more than one** module shares the stem: an ambiguous
    /// short spelling resolves to nothing rather than to whichever came first,
    /// so it fails as the unresolved name it is (E0014).
    ///
    /// A candidate *below* the written path is not a match either. `a/b` and a
    /// module `a/b/b` share the stem `b`, and answering the child would turn a
    /// namespace into one of its own members — a `use a::b;` reaching somewhere
    /// nobody wrote. The stdlib build collapses that shape before it gets here
    /// (`axle/lang/lang.axle` is the module `std/lang`), which is why the case
    /// is a guard rather than a bug: this rule does not depend on it having
    /// done so.
    pub fn canonical_module_path<'a>(&'a self, written: &'a str) -> &'a str {
        if self.modules.iter().any(|m| m.path == written) {
            return written;
        }
        let Some((root, stem)) = written.rsplit_once('/') else {
            return written;
        };
        let (prefix, suffix) = (format!("{root}/"), format!("/{stem}"));
        let below = format!("{written}/");
        let mut matches = self.modules.iter().filter(|m| {
            m.path.starts_with(&prefix) && m.path.ends_with(&suffix) && !m.path.starts_with(&below)
        });
        match (matches.next(), matches.next()) {
            (Some(only), None) => only.path.as_str(),
            _ => written,
        }
    }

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

    /// Deserialize a blob produced by [`Self::encode`].
    ///
    /// Rejects any input not fully consumed: `encode` always produces a
    /// buffer with no residue, so trailing bytes after a complete
    /// record signal a corrupt / concatenated blob rather than a valid
    /// payload. Accepts any `schema_version` — a loader that requires
    /// the current schema uses [`Self::decode_checked`].
    pub fn decode(bytes: &[u8]) -> Result<Self, bincode::error::DecodeError> {
        let (value, consumed) =
            bincode::serde::decode_from_slice(bytes, bincode::config::standard())?;
        if consumed != bytes.len() {
            return Err(bincode::error::DecodeError::Other(
                "stdlib metadata blob has trailing bytes after a complete record",
            ));
        }
        Ok(value)
    }

    /// Decode and reject a stale schema. Returns
    /// [`MetaDecodeError::SchemaMismatch`] — the loud, typed failure a
    /// loader turns into "binary corrupt — reinstall" — when the blob's
    /// `schema_version` does not match [`CURRENT_SCHEMA_VERSION`].
    ///
    /// # Errors
    ///
    /// - [`MetaDecodeError::Bincode`] if the bytes do not decode.
    /// - [`MetaDecodeError::SchemaMismatch`] if the schema version
    ///   differs from the compiler's.
    pub fn decode_checked(bytes: &[u8]) -> Result<Self, MetaDecodeError> {
        let meta = Self::decode(bytes).map_err(MetaDecodeError::Bincode)?;
        if meta.schema_version != CURRENT_SCHEMA_VERSION {
            return Err(MetaDecodeError::SchemaMismatch {
                found: meta.schema_version,
                expected: CURRENT_SCHEMA_VERSION,
            });
        }
        Ok(meta)
    }

    /// Locate a function by its fully-qualified name. Returns
    /// `None` if either the module or the function is missing.
    pub fn lookup_function(&self, module: &str, name: &str) -> Option<&HirFunctionExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.functions.iter().find(|f| f.name == name)
    }

    /// Locate the `n`-th (0-based) export whose fully-qualified name is
    /// `name`. A generic stdlib class exports one body per overload under
    /// the same `Class.method` key (`ArrayList.sort` × N), in declaration
    /// order; `register_methods` walks the class's `methods` list in the
    /// same order and needs the k-th body for the k-th occurrence rather
    /// than always the first. For a unique name, `n == 0` is exactly
    /// [`Self::lookup_function`] — non-overloaded classes are unaffected.
    pub fn lookup_function_nth(
        &self,
        module: &str,
        name: &str,
        n: usize,
    ) -> Option<&HirFunctionExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.functions.iter().filter(|f| f.name == name).nth(n)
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

    /// Locate a trait by module + name. Used by user-compilation
    /// sema to validate `class X implements Y` against the stdlib
    /// declaration and to type-check arguments of functions taking
    /// a trait receiver.
    pub fn lookup_trait(&self, module: &str, name: &str) -> Option<&HirTraitExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.traits.iter().find(|i| i.name == name)
    }

    /// Walk every module looking for a trait matching `name`.
    /// Same shadowing rule as [`Self::find_class_any_module`] —
    /// first match wins. Linear scan; traits are far rarer than
    /// classes so the per-module index built for classes isn't
    /// worth replicating here.
    pub fn find_trait_any_module(&self, name: &str) -> Option<(&str, &HirTraitExport)> {
        for m in &self.modules {
            if let Some(i) = m.hir.traits.iter().find(|i| i.name == name) {
                return Some((m.path.as_str(), i));
            }
        }
        None
    }

    /// Walk every module looking for an `enum` type export matching
    /// `name`. Same first-match shadowing as the class/trait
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

    /// Number of modules that declare an `enum` type named `name`. A count
    /// `> 1` means a bare cross-module reference (`Mode::X`) is **ambiguous**:
    /// [`find_enum_any_module`](Self::find_enum_any_module) resolves it
    /// first-wins by module iteration order, which would silently pick one
    /// enum's discriminants over the other. Callers use this to reject the
    /// ambiguity rather than miscompile. Latent today (stdlib enum names are
    /// unique), so this returns `1` for every real reference.
    pub fn enum_module_count(&self, name: &str) -> usize {
        self.modules
            .iter()
            .filter(|m| {
                m.hir
                    .types
                    .iter()
                    .any(|t| t.name == name && matches!(t.kind, HirTypeExportKind::Enum { .. }))
            })
            .count()
    }

    /// Does the module at `path` export `name` — as a function, a class, a
    /// type, or a trait?
    ///
    /// The four namespaces are asked together — see [`exports_named`].
    pub fn module_exports(&self, path: &str, name: &str) -> bool {
        self.modules
            .iter()
            .find(|m| m.path == path)
            .is_some_and(|m| exports_named(m, name))
    }

    /// The module a `use <written>::<name>;` reaches, or `None` when nothing
    /// under `written` exports `name`.
    ///
    /// Two spellings resolve, and the second is what makes a short path a
    /// feature rather than an accident: the module named **exactly**, and any
    /// module **below** it. `use std::libc::malloc;` names the group `std/libc`
    /// and finds the symbol in `std/libc/mem`; `use std::io::malloc;` names a
    /// group that holds no such symbol and finds nothing — which is the whole
    /// point of asking. Exact wins over below, so a symbol declared in an
    /// umbrella module is never shadowed by a same-named one in a child.
    pub fn resolve_import(&self, written: &str, name: &str) -> Option<&str> {
        let canonical = self.canonical_module_path(written);
        let below = format!("{canonical}/");
        let mut child = None;
        for m in &self.modules {
            let under = m.path == canonical || m.path.starts_with(&below);
            if !under || !exports_named(m, name) {
                continue;
            }
            // The module named exactly answers outright; a child is held in
            // case nothing better turns up, so the first one found wins only
            // among children.
            if m.path == canonical {
                return Some(&m.path);
            }
            child = child.or(Some(m.path.as_str()));
        }
        child
    }

    /// What `module` declares `name` as — exactly that module, no walk.
    ///
    /// The question an import answers and a library-wide search cannot.
    /// `std/io` declares `trait InputStream` and `std/net` a `class` of the
    /// same name; asked of the library, the first module wins and the path the
    /// author wrote is thrown away. Asked of the module their `use` resolved
    /// to, there is one answer.
    ///
    /// Order within a module is `class`, `trait`, `type` — a single module
    /// declaring one name twice is a stdlib build error, not a case to
    /// arbitrate here.
    pub fn declared_kind_in(&self, module: &str, name: &str) -> Option<StdlibKind> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        if m.hir.classes.iter().any(|c| c.name == name) {
            return Some(StdlibKind::Class);
        }
        if m.hir.traits.iter().any(|t| t.name == name) {
            return Some(StdlibKind::Trait);
        }
        if m.hir.types.iter().any(|t| t.name == name) {
            return Some(StdlibKind::Type);
        }
        None
    }

    /// Does anything under `written` export `name` as a **class member** —
    /// `Math::floorToInt` is filed under the key `Math.floorToInt`?
    ///
    /// Asked separately from [`Self::resolve_import`] because the two failures
    /// deserve different words. A member imported as if it were a free function
    /// is not a wrong path: the author found the right module, and the fix is
    /// `Math::floorToInt(...)` at the call site, which is what the existing
    /// E0002 says. Reporting "this module exports no such name" instead would
    /// send them looking for a module that is already correct.
    pub fn resolves_as_member(&self, written: &str, name: &str) -> bool {
        let canonical = self.canonical_module_path(written);
        let below = format!("{canonical}/");
        let suffix = format!("{}{}", crate::naming::LLVM_SEP, name);
        self.modules
            .iter()
            .filter(|m| m.path == canonical || m.path.starts_with(&below))
            .any(|m| m.hir.functions.iter().any(|f| f.name.ends_with(&suffix)))
    }

    /// The first module that exports `name`, whatever its path — the suggestion
    /// an unresolved import is answered with. `None` when the symbol exists
    /// nowhere in the library, which is a different message to write: a
    /// misspelling rather than a misplaced path.
    pub fn symbol_home(&self, name: &str) -> Option<&str> {
        self.modules
            .iter()
            .find(|m| exports_named(m, name))
            .map(|m| m.path.as_str())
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
            // given name wins (shadowing: earlier modules take
            // precedence).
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
                    param_names: vec!["line".into()],
                    return_type: HirTypeRef::Void,
                    throws: vec![],
                    is_native: true,
                    is_static: false,
                    ffi_symbol: Some("__axle_stdlib_io_println".into()),
                    link_name: None,
                    visibility: Visibility::Public,
                    doc: None,
                    generic_body: None,
                    generic_body_refs: None,
                    returns_borrowed_field: false,
                }],
                classes: vec![],
                traits: vec![HirTraitExport {
                    name: "Runnable".into(),
                    methods: vec![HirTraitMethodExport {
                        name: "run".into(),
                        params: vec![],
                        return_type: HirTypeRef::Void,
                        throws: vec![],
                        default_body: None,
                        default_body_refs: None,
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
            restored
                .prelude
                .free_functions
                .get("println")
                .expect("println survives roundtrip")
                .name,
            "println"
        );
    }

    #[test]
    fn decode_checked_accepts_current_schema() {
        let bytes = fixture().encode().expect("serialize");
        let restored =
            StdlibMetadata::decode_checked(&bytes).expect("current-schema blob decodes checked");
        assert_eq!(restored.schema_version, CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn decode_checked_rejects_stale_schema() {
        let mut m = fixture();
        m.schema_version = CURRENT_SCHEMA_VERSION + 1;
        let bytes = m.encode().expect("serialize");
        match StdlibMetadata::decode_checked(&bytes) {
            Err(MetaDecodeError::SchemaMismatch { found, expected }) => {
                assert_eq!(found, CURRENT_SCHEMA_VERSION + 1);
                assert_eq!(expected, CURRENT_SCHEMA_VERSION);
            }
            other => panic!("expected SchemaMismatch, got {other:?}"),
        }
        // The unchecked path still accepts it (deliberate inspection).
        assert!(StdlibMetadata::decode(&bytes).is_ok());
    }

    #[test]
    fn decode_rejects_trailing_bytes() {
        let mut bytes = fixture().encode().expect("serialize");
        // A complete record followed by junk must not decode as Ok.
        bytes.extend_from_slice(&[0xff, 0xff, 0xff]);
        assert!(
            StdlibMetadata::decode(&bytes).is_err(),
            "a blob with trailing bytes after a complete record is rejected"
        );
    }

    /// Compile a blob from a metadata value built *without* the
    /// `#[serde(default)]` fields ever being set (the empty-vec / None
    /// defaults), then prove `decode` reconstructs those defaults. This
    /// exercises the backward-compat contract the `serde(default)`
    /// attributes provide.
    #[test]
    fn decode_legacy_blob_reconstructs_serde_defaults() {
        let mut m = StdlibMetadata::empty();
        m.modules.push(StdlibModule {
            path: "std/io".into(),
            hir: HirModuleExport {
                types: vec![],
                functions: vec![HirFunctionExport {
                    name: "f".into(),
                    params: vec![],
                    param_names: vec![],
                    return_type: HirTypeRef::Void,
                    throws: vec![],
                    is_native: false,
                    is_static: false,
                    ffi_symbol: None,
                    link_name: None,
                    visibility: Visibility::Public,
                    doc: None,
                    generic_body: None,
                    generic_body_refs: None,
                    returns_borrowed_field: false,
                }],
                classes: vec![],
                traits: vec![],
            },
        });
        let bytes = m.encode().expect("serialize");
        let restored = StdlibMetadata::decode(&bytes).expect("deserialize");
        let f = restored
            .lookup_function("std/io", "f")
            .expect("function survives roundtrip");
        assert!(!f.is_static, "is_static defaults to false");
        assert!(f.link_name.is_none(), "link_name defaults to None");
        assert!(f.doc.is_none(), "doc defaults to None");
    }

    #[test]
    fn roundtrip_preserves_traits() {
        let original = fixture();
        let bytes = original.encode().expect("serialize");
        let restored = StdlibMetadata::decode(&bytes).expect("deserialize");
        let runnable = restored
            .lookup_trait("std/io", "Runnable")
            .expect("Runnable survives roundtrip");
        assert_eq!(runnable.methods.len(), 1);
        assert_eq!(runnable.methods[0].name, "run");
    }

    #[test]
    fn find_trait_any_module_walks_modules() {
        let m = fixture();
        let (path, iface) = m
            .find_trait_any_module("Runnable")
            .expect("Runnable found across modules");
        assert_eq!(path, "std/io");
        assert_eq!(iface.name, "Runnable");
        assert!(m.find_trait_any_module("Ghost").is_none());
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
                    ctor_param_names: vec![],
                    ctor_throws: vec![],
                    ctor_doc: None,
                    generic_params: vec![],
                    method_docs: vec![],
                    method_slots: vec![],
                    doc: None,
                    is_exception: false,
                }],
                traits: vec![],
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
                    ctor_param_names: vec![],
                    ctor_throws: vec![],
                    ctor_doc: None,
                    generic_params: vec![],
                    method_docs: vec![],
                    method_slots: vec![],
                    doc: None,
                    is_exception: false,
                }],
                traits: vec![],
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

    /// The metadata-fuzzer invariant, as a fast unit test: encoding a value,
    /// decoding it, and re-encoding must produce **identical bytes**. This is
    /// the exact assertion `fuzz_hir_meta_roundtrip` makes
    /// (`encode(v) == encode(decode(encode(v)))`).
    ///
    /// It fails whenever a serialized field's `(value → bytes → value)` is not
    /// byte-canonical — the concrete regression being the `HashMap` fields
    /// (`internal_functions`, `prelude.{free_functions,types,builtin_classes}`),
    /// which serde emits in `HashMap` iteration order. A `decode` builds a fresh
    /// `HashMap` with a distinct random seed, so its iteration order — and thus
    /// its re-encoded bytes — differed from the original before the fields were
    /// serialized key-sorted (`serialize_map_sorted`).
    ///
    /// The maps carry several entries and the decode/encode cycle is repeated so
    /// a fresh seed is drawn each round: with seed-dependent ordering the odds of
    /// every round agreeing by chance are negligible, so the test reliably
    /// catches a regression rather than only flaking on it.
    #[test]
    fn stdlib_metadata_roundtrip_bytes_are_canonical() {
        let mut m = fixture();
        // Populate every serialized map with enough entries that a
        // seed-dependent iteration order would reorder the bytes.
        for name in ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"] {
            m.prelude
                .free_functions
                .insert(name.into(), QualifiedName::new("std/core", name));
            m.prelude.types.insert(name.into(), "std/core".into());
            m.prelude
                .builtin_classes
                .insert(name.into(), "std/core".into());
        }
        for role in [
            InternalRole::StringConcat,
            InternalRole::StringifyAndConcat,
            InternalRole::ArrayIndexGet,
            InternalRole::ArrayIndexSet,
            InternalRole::RangeExclusive,
            InternalRole::RangeInclusive,
        ] {
            m.internal_functions
                .insert(role, QualifiedName::new("std/core", "__intrinsic"));
        }

        let bytes = m.encode().expect("blob serializes");
        // Each `decode` yields a fresh `HashMap` (new random seed); the
        // re-encode must still land on the same bytes every round.
        for round in 0..16 {
            let decoded = StdlibMetadata::decode(&bytes).expect("self-produced bytes decode");
            let re_encoded = decoded.encode().expect("decoded value re-serializes");
            assert_eq!(
                bytes, re_encoded,
                "stdlib metadata bincode roundtrip is not byte-stable at round {round} — \
                 a serialized map or field is not canonically encoded"
            );
        }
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

    /// A module filed under a theme is reachable by its last segment, and one
    /// that is not filed under anything is reachable as written.
    #[test]
    fn test_canonical_module_path_resolves_a_short_spelling_to_its_module() {
        let meta = modules(&["std/io", "std/numeric/math", "std/text/regex"]);
        assert_eq!(meta.canonical_module_path("std/math"), "std/numeric/math");
        assert_eq!(meta.canonical_module_path("std/regex"), "std/text/regex");
        assert_eq!(meta.canonical_module_path("std/io"), "std/io");
    }

    /// A stem two modules share resolves to neither. Picking one would make a
    /// `use` land somewhere the reader never wrote, and the ambiguity is a name
    /// that does not resolve — which is what the caller already reports.
    #[test]
    fn test_canonical_module_path_leaves_an_ambiguous_stem_alone() {
        let meta = modules(&["std/text/parse", "std/numeric/parse"]);
        assert_eq!(meta.canonical_module_path("std/parse"), "std/parse");
    }

    /// A written path that names nothing, and one that is only a *prefix* of a
    /// module (`std::numeric`), are both left as they are: the caller
    /// classifies a prefix as a module on its own, and inventing a stem match
    /// for it would resolve a namespace to one of its children.
    #[test]
    fn test_canonical_module_path_leaves_an_unmatched_or_prefix_path_alone() {
        let meta = modules(&["std/numeric/math"]);
        assert_eq!(meta.canonical_module_path("std/numeric"), "std/numeric");
        assert_eq!(meta.canonical_module_path("std/nope"), "std/nope");
        assert_eq!(meta.canonical_module_path("bare"), "bare");
    }

    /// A namespace whose own child repeats its name stays the namespace. The
    /// stem matches, and answering the child would send `use a::b;` to `a/b/b`
    /// — somewhere nobody wrote.
    #[test]
    fn test_canonical_module_path_does_not_resolve_a_namespace_to_its_own_child() {
        let meta = modules(&["std/lang/lang", "std/lang/other"]);
        assert_eq!(meta.canonical_module_path("std/lang"), "std/lang");
    }

    fn modules(paths: &[&str]) -> StdlibMetadata {
        let mut meta = StdlibMetadata::empty();
        for p in paths {
            meta.modules.push(StdlibModule {
                path: (*p).to_string(),
                hir: Default::default(),
            });
        }
        meta
    }

    /// A module holding one function, for the import-resolution tests below.
    fn module_with_fn(path: &str, fn_name: &str) -> StdlibModule {
        StdlibModule {
            path: path.to_string(),
            hir: HirModuleExport {
                functions: vec![HirFunctionExport {
                    name: fn_name.into(),
                    params: vec![],
                    param_names: vec![],
                    return_type: HirTypeRef::Void,
                    throws: vec![],
                    is_native: false,
                    is_static: false,
                    ffi_symbol: None,
                    link_name: None,
                    visibility: Visibility::Public,
                    doc: None,
                    generic_body: None,
                    generic_body_refs: None,
                    returns_borrowed_field: false,
                }],
                ..Default::default()
            },
        }
    }

    /// `use std/io::println;` — the module names the symbol's own home.
    #[test]
    fn test_resolve_import_exact_module_resolves() {
        let meta = fixture();
        assert_eq!(meta.resolve_import("std/io", "println"), Some("std/io"));
    }

    /// `use std::libc::malloc;` — the written path names the *group*, and the
    /// symbol lives one level below it. This is what makes a short path a
    /// feature rather than an accident.
    #[test]
    fn test_resolve_import_module_below_the_written_path_resolves() {
        let mut meta = StdlibMetadata::empty();
        meta.modules.push(module_with_fn("std/libc/mem", "malloc"));
        assert_eq!(
            meta.resolve_import("std/libc", "malloc"),
            Some("std/libc/mem")
        );
        assert_eq!(meta.resolve_import("std", "malloc"), Some("std/libc/mem"));
    }

    /// The refusal the whole rule exists for: a real symbol named under a
    /// group that does not hold it. Resolving on the leaf name alone would
    /// accept it, which is why the written path is part of the question.
    #[test]
    fn test_resolve_import_wrong_group_is_refused() {
        let mut meta = StdlibMetadata::empty();
        meta.modules.push(module_with_fn("std/libc/mem", "malloc"));
        meta.modules.push(module_with_fn("std/io", "readLine"));
        assert_eq!(meta.resolve_import("std/io", "malloc"), None);
    }

    /// A module that exists nowhere resolves nothing, whatever the leaf.
    #[test]
    fn test_resolve_import_unknown_module_is_refused() {
        let meta = fixture();
        assert_eq!(meta.resolve_import("std/nowhere", "println"), None);
    }

    /// A symbol that exists nowhere is refused even under a real module.
    #[test]
    fn test_resolve_import_unknown_symbol_is_refused() {
        let meta = fixture();
        assert_eq!(meta.resolve_import("std/io", "nosuchthing"), None);
    }

    /// An umbrella declaring the name keeps it: exact beats below, so a
    /// same-named symbol in a child never shadows the one the group declares.
    #[test]
    fn test_resolve_import_exact_wins_over_a_child() {
        let mut meta = StdlibMetadata::empty();
        meta.modules.push(module_with_fn("std/text", "encode"));
        meta.modules.push(module_with_fn("std/text/url", "encode"));
        assert_eq!(meta.resolve_import("std/text", "encode"), Some("std/text"));
    }

    /// Every namespace a `use` leaf can name is asked at once, because the
    /// syntax does not say which one it means.
    #[test]
    fn test_module_exports_answers_for_every_namespace() {
        let meta = fixture();
        assert!(meta.module_exports("std/io", "println"), "a function");
        assert!(meta.module_exports("std/io", "File"), "a type");
        assert!(meta.module_exports("std/io", "Runnable"), "a trait");
        assert!(!meta.module_exports("std/io", "absent"));
        assert!(!meta.module_exports("std/nowhere", "println"));
    }

    /// The suggestion an unresolved import is answered with — and `None` when
    /// the symbol is a misspelling rather than a misplaced path.
    #[test]
    fn test_symbol_home_names_the_module_or_nothing() {
        let meta = fixture();
        assert_eq!(meta.symbol_home("println"), Some("std/io"));
        assert_eq!(meta.symbol_home("Runnable"), Some("std/io"));
        assert_eq!(meta.symbol_home("nosuchthing"), None);
    }
}
