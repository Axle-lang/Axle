//! The primitive-method table, checked against the standard library it names.
//!
//! `axle_hir_core::tables::primitive_methods` maps `receiver.method(args)` onto a stdlib
//! free function and stamps the table's declared return type on the call.
//! Neither half of that is verified anywhere else, and both fail quietly:
//!
//! * a **mistyped symbol** does not fail the build. `lower_to_free_fn` looks
//!   the name up, gets `None`, and returns `None` — which the caller reports
//!   as `E0015 method not found`. The author reads "this method does not
//!   exist" about a method that does, and nothing points at the table.
//! * a **wrong return type** is worse, because nothing reports it at all. The
//!   `ret` field is stamped on the call verbatim and never read back off the
//!   resolved function, so sema types the expression one way while codegen
//!   builds the call from the LLVM signature — the drift the whole
//!   sema-decides / codegen-transcribes contract exists to prevent.
//!
//! So the table is checked here against the shipped metadata, entry by entry:
//! the symbol exists, it is a top-level free function (a class member cannot
//! be one — `stdlib_class::synthesize` refuses a qualified key), its return
//! type is the one the table declares, and its arity leaves room for the
//! receiver the dispatcher passes as argument 0.

use std::mem;
use std::sync::OnceLock;

use axle_hir_core::naming;
use axle_hir_core::tables::primitive_methods::{NUMERIC_METHODS, STRING_METHODS};
use axle_hir_core::ty::HirType;

use axle_hir_exports::{HirFunctionExport, HirTypeRef, StdlibMetadata};

/// Merged stdlib + runtime metadata, decoded as the CLI pipeline does.
fn metadata() -> &'static StdlibMetadata {
    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut merged = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
            .expect("embedded stdlib_meta.bin must decode");
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            if let Ok(runtime) = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA) {
                let mut modules = runtime.modules;
                modules.extend(mem::take(&mut merged.modules));
                merged.modules = modules;
            }
        }
        merged
    })
}

/// The exported function a table entry names, found the way sema finds it:
/// by bare name across every module, skipping any qualified `Class.method`
/// key — those are unreachable from the primitive path by construction.
fn free_function(symbol: &str) -> Option<&'static HirFunctionExport> {
    metadata().modules.iter().find_map(|m| {
        m.hir
            .functions
            .iter()
            .find(|f| f.name == symbol && !naming::is_qualified_method_key(&f.name))
    })
}

/// Does the metadata's shallow type reference denote the same type the table
/// declares? Only the shapes a primitive method can return are answered; a
/// new one must be added here rather than silently comparing unequal.
fn same_type(declared: &HirType, exported: &HirTypeRef) -> bool {
    matches!(
        (declared, exported),
        (HirType::Bool, HirTypeRef::Bool)
            | (HirType::I32, HirTypeRef::I32)
            | (HirType::I64, HirTypeRef::I64)
            | (HirType::U8, HirTypeRef::U8)
            | (HirType::U16, HirTypeRef::U16)
            | (HirType::U32, HirTypeRef::U32)
            | (HirType::U64, HirTypeRef::U64)
            | (HirType::F32, HirTypeRef::F32)
            | (HirType::F64, HirTypeRef::F64)
            | (HirType::Char, HirTypeRef::Char)
            | (HirType::String, HirTypeRef::String)
            | (HirType::Unit, HirTypeRef::Void)
    )
}

/// Every `(method name, symbol, declared return type)` the two tables hold.
fn all_entries() -> Vec<(&'static str, &'static str, HirType)> {
    let strings = STRING_METHODS
        .iter()
        .map(|e| (e.name, e.symbol, e.ret.clone()));
    let numerics = NUMERIC_METHODS
        .iter()
        .map(|e| (e.name, e.symbol, e.ret.clone()));
    strings.chain(numerics).collect()
}

/// The failure that reads as "this method does not exist": a symbol nothing
/// declares resolves to `None` and degrades into `E0015` at the call site.
#[test]
fn test_primitive_method_symbols_all_exist_in_the_stdlib() {
    let missing: Vec<&str> = all_entries()
        .iter()
        .filter(|(_, symbol, _)| free_function(symbol).is_none())
        .map(|(_, symbol, _)| *symbol)
        .collect();
    assert!(
        missing.is_empty(),
        "these primitive-method symbols name no top-level stdlib function, so \
         the method degrades into `E0015 method not found`: {missing:?}"
    );
}

/// The failure that reads as nothing at all: sema stamps the table's return
/// type on the call while codegen builds it from the callee's signature.
#[test]
fn test_primitive_method_return_types_match_the_stdlib_declaration() {
    let mismatched: Vec<String> = all_entries()
        .iter()
        .filter_map(|(name, symbol, ret)| {
            let f = free_function(symbol)?;
            (!same_type(ret, &f.return_type)).then(|| {
                format!(
                    "{name} → {symbol}: table says {ret:?}, stdlib declares {:?}",
                    f.return_type
                )
            })
        })
        .collect();
    assert!(
        mismatched.is_empty(),
        "the table's return type is stamped on the call and never re-read from \
         the callee, so a disagreement here is sema and codegen typing one \
         expression two ways: {mismatched:#?}"
    );
}

/// The receiver is passed as argument 0, so a zero-parameter callee could
/// never have been reached with one.
#[test]
fn test_primitive_method_callees_take_the_receiver_as_argument_zero() {
    let bad: Vec<String> = all_entries()
        .iter()
        .filter_map(|(name, symbol, _)| {
            let f = free_function(symbol)?;
            f.params
                .is_empty()
                .then(|| format!("{name} → {symbol} declares no parameters"))
        })
        .collect();
    assert!(
        bad.is_empty(),
        "a primitive method lowers to `f(receiver, ..args)`, so its callee \
         takes at least the receiver: {bad:#?}"
    );
}

/// The prefix is what keeps a table symbol out of the user namespace: a
/// program writing `sqrt(x)` must get `E0002 Undefined function`, because the
/// name genuinely does not exist there rather than being masked.
#[test]
fn test_primitive_method_symbols_are_internal() {
    let public: Vec<&str> = all_entries()
        .iter()
        .filter(|(_, symbol, _)| !naming::is_internal(symbol))
        .map(|(_, symbol, _)| *symbol)
        .collect();
    assert!(
        public.is_empty(),
        "a primitive-method symbol must be `__`-prefixed, or the helper also \
         becomes a bare callable user code can collide with: {public:?}"
    );
}

/// Non-vacuity: the metadata really is populated, so the three assertions
/// above are checking a table against a library rather than against nothing.
#[test]
fn test_primitive_method_table_is_checked_against_a_populated_stdlib() {
    assert!(
        metadata().modules.len() > 10,
        "the shipped metadata decoded to almost nothing — the checks above \
         would pass by finding no disagreement in an empty library"
    );
    assert!(
        all_entries().len() > 30,
        "the tables decoded to almost nothing"
    );
}
