//! The blob round-trips, and a blob of another schema is refused.

use axle_hir_core::naming::Visibility;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::verdict::{ReturnedStorage, Wait};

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
                link_symbol: None,
                visibility: Visibility::Public,
                doc: None,
                generic_body: None,
                generic_body_refs: None,
                returns_borrowed_field: false,
                returns_fresh_alloc: false,
                kept_params: Vec::new(),
                param_ownership: Vec::new(),
                wait: Wait::Returns,
                returned_argument: None,
            }],
            classes: vec![],
            traits: vec![HirTraitExport {
                name: "Runnable".into(),
                generic_params: vec![],
                methods: vec![HirTraitMethodExport {
                    name: "run".into(),
                    receiver: None,
                    params: vec![],
                    param_ownership: vec![],
                    return_type: HirTypeRef::Void,
                    throws: vec![],
                    default_body: None,
                    default_body_refs: None,
                }],
                extends: vec![],
            }],
            consts: Vec::new(),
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

/// The export keeps one bit, so the stamp it rebuilds is the one pair
/// `drop_insertion` writes for a proven function and the conservative stamp
/// otherwise. Reddens when the rebuild names another pass or reason: the
/// consumer's dump would credit a proof to a pass that did not make it.
#[test]
fn returned_storage_stamp_rebuilds_the_provenance_drop_insertion_writes() {
    let mut export = fixture().modules[0].hir.functions[0].clone();
    assert_eq!(
        export.returned_storage_stamp(),
        Stamped::conservative(ReturnedStorage::Unproven)
    );
    export.returns_fresh_alloc = true;
    assert_eq!(
        export.returned_storage_stamp(),
        Stamped::new(
            ReturnedStorage::FreshAlloc,
            PassId::DropInsertion,
            Reason::EveryReturnPathFreshAlloc
        )
    );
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
                link_symbol: None,
                visibility: Visibility::Public,
                doc: None,
                generic_body: None,
                generic_body_refs: None,
                returns_borrowed_field: false,
                returns_fresh_alloc: false,
                kept_params: Vec::new(),
                param_ownership: Vec::new(),
                wait: Wait::Returns,
                returned_argument: None,
            }],
            classes: vec![],
            traits: vec![],
            consts: Vec::new(),
        },
    });
    let bytes = m.encode().expect("serialize");
    let restored = StdlibMetadata::decode(&bytes).expect("deserialize");
    let f = restored
        .lookup_function("std/io", "f")
        .expect("function survives roundtrip");
    assert!(!f.is_static, "is_static defaults to false");
    assert!(f.link_symbol.is_none(), "link_symbol defaults to None");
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
/// (which it caches). Two modules, each declaring a class —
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
                traits: vec![],
                ctor_params: vec![],
                ctor_param_names: vec![],
                ctor_throws: vec![],
                ctor_kept_params: vec![],
                ctor_param_ownership: Vec::new(),
                ctor_doc: None,
                generic_params: vec![],
                method_docs: vec![],
                method_slots: vec![],
                abstract_instances: vec![],
                doc: None,
                is_exception: false,
                has_destructor: false,
            }],
            traits: vec![],
            consts: Vec::new(),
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
                traits: vec![],
                ctor_params: vec![],
                ctor_param_names: vec![],
                ctor_throws: vec![],
                ctor_kept_params: vec![],
                ctor_param_ownership: Vec::new(),
                ctor_doc: None,
                generic_params: vec![],
                method_docs: vec![],
                method_slots: vec![],
                abstract_instances: vec![],
                doc: None,
                is_exception: false,
                has_destructor: false,
            }],
            traits: vec![],
            consts: Vec::new(),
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
                link_symbol: None,
                visibility: Visibility::Public,
                doc: None,
                generic_body: None,
                generic_body_refs: None,
                returns_borrowed_field: false,
                returns_fresh_alloc: false,
                kept_params: Vec::new(),
                param_ownership: Vec::new(),
                wait: Wait::Returns,
                returned_argument: None,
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
