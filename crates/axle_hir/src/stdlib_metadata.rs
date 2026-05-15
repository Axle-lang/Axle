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
//!   via serde so a single `bincode::serialize` / `::deserialize`
//!   round-trips the whole graph.
//! - HIR types are mirrored as **shallow export structs** rather
//!   than re-using the full `HirType` / `HirFunction` types — the
//!   latter hold `Box<Self>` / `Vec<HirStmt>` trees that aren't
//!   meant to leave the compile session. `HirTypeRef` below covers
//!   the shallow subset that user programs actually observe at
//!   link time.
//! - `schema_version` is a monotonic integer. Bumping it invalidates
//!   every previously built `stdlib_meta.bin`. The loader compares
//!   against `CURRENT_SCHEMA_VERSION` and refuses mismatches
//!   loudly: a `axle.exe` with stale metadata is broken by
//!   construction.
//!

use axle_common::abi::{fn_name, mod_path, symbol};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

/// Current on-disk schema version. Increment on any breaking
/// change to the shapes below.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

/// Fully-qualified names of stdlib-defined exception classes.
///
/// Runtime Rust code (`axle_stdlib/native/marshal.rs`) and HIR-level
/// exception checks both need to agree on the spelling. Centralising
/// them here keeps the two sides in lockstep.
pub mod exception_class_name {
    pub const IO_EXCEPTION: &str = "std/lang::IOException";
    pub const FILE_NOT_FOUND: &str = "std/lang::FileNotFoundException";
    pub const PARSE_EXCEPTION: &str = "std/lang::ParseException";
    pub const INDEX_OUT_OF_BOUNDS: &str = "std/lang::IndexOutOfBoundsException";
    pub const ILLEGAL_ARGUMENT: &str = "std/lang::IllegalArgumentException";
    pub const NULL_POINTER: &str = "std/lang::NullPointerException";
    pub const ARITHMETIC: &str = "std/lang::ArithmeticException";
    pub const NO_SUCH_ELEMENT: &str = "std/lang::NoSuchElementException";
    pub const UNSUPPORTED_OPERATION: &str = "std/lang::UnsupportedOperationException";
    pub const ILLEGAL_STATE: &str = "std/lang::IllegalStateException";
}

/// Top-level container — everything `axle.exe` needs to know about
/// its stdlib, bincode-serialized into a single blob.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// `InternalRole::SpawnTask` → `"std/concurrent::__spawn_task"`).
    pub internal_functions: HashMap<InternalRole, QualifiedName>,
    /// Lazy O(1) class lookup index, built on first call to
    /// [`Self::find_class_any_module`]. The naive linear scan was
    /// O(M × C) and called per `use` declaration during sema.
    /// Cached as `(module_idx, class_idx)` because returning
    /// `&HirClassExport` directly would borrow from `self.modules`
    /// and conflict with the cell's interior borrow on first init.
    ///
    /// `serde(skip)` keeps the serialized blob unchanged — the
    /// index is derived state, not authoritative.
    #[serde(skip)]
    class_index: OnceLock<HashMap<String, (usize, usize)>>,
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

    /// Build metadata with all standard internal-role bindings
    /// pre-populated from `axle_common::abi` constants. Used by
    /// `compile_hir_to_module` so `AbiResolver::resolve_internal`
    /// never needs a hardcoded fallback.
    ///
    /// Runtime-primitive roles (Throw, Free, …) are stored with
    /// an empty module string; `AbiResolver` treats an empty module
    /// as "use the name directly, no stdlib mangling".
    pub fn with_defaults() -> Self {
        let mut m = Self::empty();
        // Stdlib roles — resolved via stdlib_symbol::mangle(module, name).
        //
        // `StringConcat` and `StringifyAndConcat` intentionally
        // resolve to the *same* FFI symbol (`__string_concat`): the
        // difference between the two roles is codegen-side, not
        // callee-side. For `StringifyAndConcat`, codegen lowers each
        // non-string operand through its primitive-to-string builtin
        // *before* the call, so the callee always receives two
        // already-stringified operands — there is deliberately no
        // separate `__stringify` symbol.
        let stdlib_roles: &[(InternalRole, &str, &str)] = &[
            (
                InternalRole::StringConcat,
                mod_path::TEXT,
                fn_name::STRING_CONCAT_INTERNAL,
            ),
            (
                InternalRole::StringifyAndConcat,
                mod_path::TEXT,
                fn_name::STRING_CONCAT_INTERNAL,
            ),
            (
                InternalRole::SpawnTask,
                mod_path::CONCURRENT,
                fn_name::SPAWN_TASK_INTERNAL,
            ),
            (
                InternalRole::MakeAsyncFuture,
                mod_path::CONCURRENT,
                fn_name::SPAWN_TASK_INTERNAL,
            ),
            (
                InternalRole::AwaitFuture,
                mod_path::CONCURRENT,
                fn_name::FUTURE_GET_INTERNAL,
            ),
            (
                InternalRole::FutureGet,
                mod_path::CONCURRENT,
                fn_name::FUTURE_GET_INTERNAL,
            ),
            (
                InternalRole::ArrayIndexGet,
                mod_path::COLLECTIONS,
                fn_name::ARRAY_INDEX_GET,
            ),
            (
                InternalRole::ArrayIndexSet,
                mod_path::COLLECTIONS,
                fn_name::ARRAY_INDEX_SET,
            ),
            (
                InternalRole::RangeExclusive,
                mod_path::COLLECTIONS,
                fn_name::RANGE_EXCLUSIVE,
            ),
            (
                InternalRole::RangeInclusive,
                mod_path::COLLECTIONS,
                fn_name::RANGE_INCLUSIVE,
            ),
        ];
        for (role, module, name) in stdlib_roles {
            m.internal_functions
                .insert(*role, QualifiedName::new(*module, *name));
        }
        // Runtime-primitive roles — empty module signals "direct symbol, no mangle".
        let runtime_roles: &[(InternalRole, &str)] = &[
            (InternalRole::Throw, symbol::THROW),
            (InternalRole::Free, symbol::FREE),
            (InternalRole::ArenaAllocate, symbol::ARENA_ALLOCATE),
            (InternalRole::ArenaReset, symbol::ARENA_RESET),
            (InternalRole::SharedAllocate, symbol::SHARED_ALLOC),
            (InternalRole::SharedFree, symbol::SHARED_FREE),
            (InternalRole::RefcountInc, symbol::REFCOUNT_INCREMENT),
            (InternalRole::RefcountDec, symbol::REFCOUNT_DECREMENT),
        ];
        for (role, sym) in runtime_roles {
            m.internal_functions
                .insert(*role, QualifiedName::new("", *sym));
        }
        m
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
}

/// A type declared in a stdlib module (`struct`, `enum`,
/// `type` alias, …).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirTypeExport {
    pub name: String,
    pub kind: HirTypeExportKind,
}

/// Flavour of a declared type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HirTypeExportKind {
    /// Struct with named fields.
    Struct { fields: Vec<(String, HirTypeRef)> },
    /// Enum with positional variants.
    Enum { variants: Vec<String> },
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
    /// Classes this one extends (transitively — first entry is
    /// the immediate parent).
    pub extends: Vec<String>,
    /// Interfaces it implements.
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
    pub return_type: HirTypeRef,
    /// Fully-qualified exception names the function declares.
    pub throws: Vec<String>,
    /// `true` for declarations backed by a `#[axle_native]` FFI
    /// symbol. Non-native fns (factories, glue) are compiled into
    /// `stdlib.bc`.
    pub is_native: bool,
    /// Mangled `extern "C"` symbol — present iff `is_native`.
    pub ffi_symbol: Option<String>,
    pub visibility: Visibility,
}

/// Visibility of a class member or a module-level declaration.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Visibility {
    #[default]
    Public,
    Protected,
    Private,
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
    Future(Box<HirTypeRef>),
    AsyncFuture(Box<HirTypeRef>),
    /// Reference to a generic type parameter declared on the
    /// enclosing class (e.g. `T` in `class ArrayList<T>`). `idx`
    /// is the position in the class's `generic_params` list.
    /// User-compilation sema substitutes this with the concrete
    /// type arg at each instantiation site.
    TypeParam(u32),
}

/// Prelude — the subset auto-imported into every user file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PreludeSpec {
    /// Free function name → where it comes from.
    pub free_functions: HashMap<String, QualifiedName>,
    /// Type name → module that declares it.
    pub types: HashMap<String, String>,
    /// Class name → module path of every "builtin class".
    /// Sema autoloads each entry (no `use` required) and routes
    /// any of its methods whose name matches a `BuiltinId`
    /// through the codegen's typed-variadic dispatch instead of
    /// per-type FFI symbols. Side effect : those builtin names
    /// are hidden from bare-name resolution so the only path to
    /// e.g. `println(x)` is `Console.println(x)`.
    #[serde(default)]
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
/// (`spawn` → `__spawn_task`, `a + b` on strings →
/// `__string_concat`, …).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InternalRole {
    SpawnTask,
    AwaitFuture,
    MakeAsyncFuture,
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
    FutureGet,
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
                }],
                functions: vec![HirFunctionExport {
                    name: "println".into(),
                    params: vec![HirTypeRef::String],
                    return_type: HirTypeRef::Void,
                    throws: vec![],
                    is_native: true,
                    ffi_symbol: Some("__axle_stdlib_io_println".into()),
                    visibility: Visibility::Public,
                }],
                classes: vec![],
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
        let bytes = bincode::serialize(&original).expect("serialize");
        let restored: StdlibMetadata = bincode::deserialize(&bytes).expect("deserialize");
        assert_eq!(restored.modules.len(), 1);
        assert_eq!(restored.modules[0].path, "std/io");
        assert_eq!(
            restored.prelude.free_functions.get("println").unwrap().name,
            "println"
        );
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
                }],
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
                }],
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
