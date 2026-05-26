//! Rust-side `#[axle_native]` extraction + cross-checking against
//! the `native fn` declarations in `.axle` siblings.
//!
//! Walks each `native/<group>/<stem>.rs` (and its dir-siblings) via
//! `syn::parse_str`, recovers per-T symbols from known `paste!`
//! macros (`impl_arraylist_for`, `impl_hashset_hashable`,
//! `impl_hashmap_for`, `hashmap_for_v`), and asserts every
//! `native fn` in the `.axle` is satisfied by a Rust export.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use super::BuildError;

/// Scan a `native/*.rs` file for `#[axle_native]` attributes and
/// collect the names of the annotated functions. The coherence
/// check is "every `native fn` in the .axle file has a
/// correspondingly-named Rust fn"; signature cross-checking is a
/// follow-up.
pub(crate) fn extract_axle_native_symbols(path: &Path) -> Result<HashSet<String>, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let file: syn::File = syn::parse_str(&text).map_err(|e| e.to_string())?;

    let mut out = HashSet::new();
    for item in file.items {
        match item {
            syn::Item::Fn(func) if has_axle_native_attr(&func.attrs) => {
                out.insert(func.sig.ident.to_string());
            }
            syn::Item::Macro(m) => collect_macro_generated_symbols(&m, &mut out),
            _ => {}
        }
    }
    Ok(out)
}

/// Known macros in `native/collections/generic.rs` that synthesise
/// per-T `#[axle_native]` symbols via `paste!`. `syn::parse_str`
/// can't expand them, so build.rs re-derives the symbol names
/// from the macro arguments. Adding a new fan-out macro to the
/// stdlib means adding a branch here.
fn collect_macro_generated_symbols(m: &syn::ItemMacro, out: &mut HashSet<String>) {
    let Some(name) = m.mac.path.segments.last().map(|s| s.ident.to_string()) else {
        return;
    };
    let idents = leading_idents(m.mac.tokens.clone());
    match name.as_str() {
        "impl_arraylist_for" => {
            if let Some(dim) = idents.first() {
                for method in ARRAYLIST_METHODS {
                    out.insert(format!(
                        "__axle_stdlib_collections_ArrayList_{}_{}",
                        dim, method
                    ));
                }
            }
        }
        "impl_hashset_hashable" => {
            if let Some(dim) = idents.first() {
                for method in HASHSET_METHODS {
                    out.insert(format!(
                        "__axle_stdlib_collections_HashSet_{}_{}",
                        dim, method
                    ));
                }
            }
        }
        "impl_hashmap_for" => {
            // Args: $kdim, $K, $KS, $k_to_store, $vdim, $V, $VS, …
            // — kdim at index 0, vdim at index 4.
            if let (Some(k), Some(v)) = (idents.first(), idents.get(4)) {
                for method in HASHMAP_METHODS {
                    out.insert(format!(
                        "__axle_stdlib_collections_HashMap_{}_{}_{}",
                        k, v, method
                    ));
                }
            }
        }
        "hashmap_for_v" => {
            // Fans out V over the four mono dims for a fixed K dim.
            if let Some(k) = idents.first() {
                for v in ["i32", "i64", "f64", "string"] {
                    for method in HASHMAP_METHODS {
                        out.insert(format!(
                            "__axle_stdlib_collections_HashMap_{}_{}_{}",
                            k, v, method
                        ));
                    }
                }
            }
        }
        _ => {}
    }
}

/// All `__axle_stdlib_collections_ArrayList_<dim>_<method>` suffixes
/// the `impl_arraylist_for!` macro emits. `new` is the synthetic
/// ctor.
const ARRAYLIST_METHODS: &[&str] = &[
    "new", "add", "get", "set", "removeAt", "indexOf", "contains", "size", "isEmpty", "clear",
];

const HASHSET_METHODS: &[&str] = &[
    "new", "add", "remove", "contains", "size", "isEmpty", "clear",
];

const HASHMAP_METHODS: &[&str] = &[
    "new",
    "put",
    "get",
    "remove",
    "containsKey",
    "size",
    "isEmpty",
    "clear",
];

/// Walk a macro-invocation token stream and pull out top-level
/// identifiers in order, stopping at the first non-`,`-separated
/// non-ident. Used to recover macro args without re-implementing a
/// full parser.
fn leading_idents(tokens: proc_macro2::TokenStream) -> Vec<String> {
    let mut out = Vec::new();
    for tt in tokens {
        match tt {
            proc_macro2::TokenTree::Ident(id) => out.push(id.to_string()),
            proc_macro2::TokenTree::Punct(p) if p.as_char() == ',' => {}
            _ => break,
        }
    }
    out
}

fn has_axle_native_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path()
            .segments
            .last()
            .map(|seg| seg.ident == "axle_native")
            .unwrap_or(false)
    })
}

/// Validator. Enforces that every `native fn` declared in the
/// `.axle` has a Rust export under the mangled name. The reverse
/// direction (every Rust `#[axle_native]` referenced by the
/// `.axle`) is noisier because of compiler-internal fns like
/// `__string_concat` and is a follow-up.
pub(crate) fn validate_coherence(
    module_path: &str,
    axle_file: &Path,
    rust_symbols: &HashSet<String>,
) -> Result<(), BuildError> {
    let text = fs::read_to_string(axle_file).map_err(BuildError::from)?;
    let axle_natives = collect_axle_native_names(&text);
    let prelude_names: HashSet<String> = super::metadata::load_prelude_toml()
        .map(|p| p.free_fns.into_iter().map(|(n, _)| n).collect())
        .unwrap_or_default();

    let mut issues = Vec::new();
    for nref in &axle_natives {
        // Generic-class methods fan out into one symbol per mono-dim
        // combination, which sema mangles through
        // `mangle_generic_method`. The Rust side typically generates
        // those symbols via `paste!` macros — `syn::parse_str` can't
        // expand them, so the scanner sees the macro invocation only,
        // not the per-T symbol names (`collect_macro_generated_symbols`
        // recovers them for the macros we know about; an unknown macro
        // contributes nothing). Probe just one expected symbol per
        // method here; the linker catches any straggler at user-program
        // link time anyway.
        let expected_symbols: Vec<String> = match &nref.class {
            Some((cls, arity)) if *arity > 0 => {
                let dims: Vec<&str> = std::iter::repeat_n("i32", *arity).collect();
                // `dims` is all-`"i32"` (a valid mono dimension), so
                // the mangling cannot fail — `expect` documents that.
                vec![axle_common::abi::stdlib_symbol::mangle_generic_method(
                    module_path,
                    cls.as_str(),
                    &dims,
                    &nref.method,
                )
                .expect("i32 is a valid mono dimension")]
            }
            class => {
                let cls = class.as_ref().map(|(n, _)| n.as_str());
                vec![mangle_axle_to_ffi(module_path, cls, &nref.method)]
            }
        };
        // Prelude free functions keep the flat
        // `__axle_stdlib_{module}_{name}` shape even when they're
        // syntactically wrapped in a class (e.g. `System.exit` in
        // system.axle, because the parser still rejects top-level
        // `native fn`). Accept either class-qualified or
        // free-function mangling for prelude names.
        let free_style = mangle_axle_to_ffi(module_path, None, &nref.method);
        let prelude_satisfied =
            prelude_names.contains(&nref.method) && rust_symbols.contains(&free_style);

        let missing: Vec<&str> = expected_symbols
            .iter()
            .filter(|s| !rust_symbols.contains(s.as_str()) && !prelude_satisfied)
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            let expected_where = match &nref.class {
                Some((cls, arity)) if *arity > 0 => {
                    format!("generic method `{}<...>.{}`", cls, nref.method)
                }
                Some((cls, _)) => format!("method `{}.{}`", cls, nref.method),
                None => format!("free function `{}`", nref.method),
            };
            issues.push(format!(
                "native {} in `{}` is missing Rust symbol(s): {} — expected in native/{}.rs",
                expected_where,
                axle_file.display(),
                missing.join(", "),
                module_path.trim_start_matches("std/"),
            ));
        }
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(BuildError::from(issues.join("\n")))
    }
}

/// FFI mangling. Thin wrappers over
/// `axle_common::abi::stdlib_symbol::{mangle, mangle_method}` so
/// the build pipeline and the codegen consume the same canonical
/// shape.
///
/// `std/io::println`             → `__axle_stdlib_io_println`
/// `std/io::File.readAll`        → `__axle_stdlib_io_File_readAll`
/// `std/io::__string_concat`     → `__axle_stdlib_io___string_concat`
fn mangle_axle_to_ffi(module_path: &str, class: Option<&str>, method: &str) -> String {
    match class {
        Some(cls) => axle_common::abi::stdlib_symbol::mangle_method(module_path, cls, method),
        None => axle_common::abi::stdlib_symbol::mangle(module_path, method),
    }
}

/// One `native fn` declaration recovered from an `.axle` file.
struct NativeFnRef {
    /// `Some((class_name, generic_arity))` for methods, `None` for
    /// free functions. `generic_arity` is the class's
    /// `<T, ...>` parameter count — 0 for non-generic classes,
    /// drives Step B's per-T-dim symbol fan-out.
    class: Option<(String, usize)>,
    method: String,
}

/// Return `true` if a declaration carries a `@link_name("symbol")`
/// annotation — those declarations resolve to a direct linker symbol
/// (libc, libm, …) and do not require a matching Rust `#[axle_native]`
/// export. The coherence check skips them.
fn has_link_name_attr(decl: &axle_ast::Declaration) -> bool {
    decl.annotations.iter().any(|a| a.name == "link_name")
}

/// Collect every `native fn` in an `.axle` file using the real
/// `axle_parser`. Running the real parser (rather than a regex
/// walker) adds ~1 ms per module — negligible against sema +
/// codegen.
fn collect_axle_native_names(text: &str) -> Vec<NativeFnRef> {
    let Ok(tokens) = axle_lexer::tokenize(text) else {
        return Vec::new();
    };
    let Ok(program) = axle_parser::parse(tokens) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for decl in &program.declarations {
        // `@link_name(...)` bypasses the standard
        // `__axle_stdlib_*` mangling and resolves to a direct linker
        // symbol (libc / libm). No Rust `#[axle_native]` export is
        // expected — skip the coherence check.
        if has_link_name_attr(decl) {
            continue;
        }
        match &decl.kind {
            axle_ast::DeclarationKind::Function(f) if f.is_native => {
                out.push(NativeFnRef {
                    class: None,
                    method: f.name.clone(),
                });
            }
            axle_ast::DeclarationKind::Class(c) => {
                let arity = c.generic_params.len();
                for m in &c.members {
                    if let axle_ast::ClassMember::Method(fd) = m {
                        if fd.is_native {
                            out.push(NativeFnRef {
                                class: Some((c.name.clone(), arity)),
                                method: fd.name.clone(),
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}
