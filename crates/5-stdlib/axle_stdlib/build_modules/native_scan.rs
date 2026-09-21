//! Rust-side `#[axle_native]` extraction + cross-checking against
//! the `extern "C" fn` declarations in `.axle` siblings.
//!
//! Walks each `native/<group>/<stem>.rs` (and its dir-siblings) via
//! `syn::parse_str`, collects the `#[axle_native]` function names, and
//! asserts every `extern "C" fn` in the `.axle` is satisfied by a Rust
//! export.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::{fs, iter};

use axle_ast::{AxleType, ClassMember, DeclarationKind, ExternLink};
use axle_common::abi::stdlib_symbol;

use super::{metadata, BuildError};

/// The shape of one `#[axle_native]` Rust shim, recovered for the
/// coherence check: total declared parameter count and how many of
/// those are `*mut AxleException` (the throwing-ABI placeholder codegen
/// omits at the call site). `param_count - exc_ptr_count` is the
/// "real" arity — the receiver + user args the call site passes.
#[derive(Clone, Copy)]
pub(crate) struct RustSig {
    pub(crate) param_count: usize,
    pub(crate) exc_ptr_count: usize,
}

/// Scan a `native/*.rs` file for `#[axle_native]` attributes and map each
/// annotated function's symbol name to its [`RustSig`]. The coherence
/// check pairs every `.axle` `extern "C" fn` with a correspondingly-named
/// Rust shim AND verifies their receiver + arity agree.
pub(crate) fn extract_axle_native_symbols(path: &Path) -> Result<HashMap<String, RustSig>, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let file: syn::File = syn::parse_str(&text).map_err(|e| e.to_string())?;

    let mut out = HashMap::new();
    for item in file.items {
        if let syn::Item::Fn(func) = item {
            if has_axle_native_attr(&func.attrs) {
                let exc_ptr_count = func
                    .sig
                    .inputs
                    .iter()
                    .filter(|arg| match arg {
                        syn::FnArg::Typed(pt) => is_axle_exception_ptr(&pt.ty),
                        syn::FnArg::Receiver(_) => false,
                    })
                    .count();
                out.insert(
                    func.sig.ident.to_string(),
                    RustSig {
                        param_count: func.sig.inputs.len(),
                        exc_ptr_count,
                    },
                );
            }
        }
    }
    Ok(out)
}

/// `true` when `ty` is a raw pointer to a type whose last path segment
/// is `AxleException` — the throwing-native error placeholder.
fn is_axle_exception_ptr(ty: &syn::Type) -> bool {
    let syn::Type::Ptr(ptr) = ty else {
        return false;
    };
    let syn::Type::Path(tp) = ptr.elem.as_ref() else {
        return false;
    };
    tp.path
        .segments
        .last()
        .map(|seg| seg.ident == "AxleException")
        .unwrap_or(false)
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

/// Validator. Enforces that every `extern "C" fn` declared in the
/// `.axle` has a Rust export under the mangled name. The reverse
/// direction (every Rust `#[axle_native]` referenced by the
/// `.axle`) is noisier because of compiler-internal fns like
/// `__string_concat` and is a follow-up.
pub(crate) fn validate_coherence(
    module_path: &str,
    axle_file: &Path,
    rust_symbols: &HashMap<String, RustSig>,
) -> Result<(), BuildError> {
    let text = fs::read_to_string(axle_file).map_err(BuildError::from)?;
    let axle_natives = collect_axle_native_names(&text).map_err(BuildError::from)?;
    let prelude_names: HashSet<String> = metadata::load_prelude_toml()
        .map(|p| p.free_fns.into_iter().map(|(n, _)| n).collect())
        .unwrap_or_default();

    let mut issues = Vec::new();
    for nref in &axle_natives {
        // A `extern "C" fn` inside a generic class fans out into one symbol
        // per mono-dim combination, which sema mangles through
        // `mangle_generic_method`. The Rust side must export each of
        // those per-T symbols (as plain `#[axle_native]` fns). Probe
        // just one representative here — the all-`i32` mangling; the
        // linker catches any missing per-T straggler at user-program
        // link time anyway.
        let expected_symbols: Vec<String> = match &nref.class {
            Some((cls, arity)) if *arity > 0 => {
                let dims: Vec<&str> = iter::repeat_n("i32", *arity).collect();
                // `dims` is all-`"i32"` (a valid mono dimension), so
                // the mangling cannot fail — `expect` documents that.
                vec![stdlib_symbol::mangle_generic_method(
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
        // `extern "C" fn`). Accept either class-qualified or
        // free-function mangling for prelude names.
        let free_style = mangle_axle_to_ffi(module_path, None, &nref.method);
        let prelude_satisfied =
            prelude_names.contains(&nref.method) && rust_symbols.contains_key(&free_style);

        let missing: Vec<&str> = expected_symbols
            .iter()
            .filter(|s| !rust_symbols.contains_key(s.as_str()) && !prelude_satisfied)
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
            continue;
        }

        // Receiver + arity coherence on the symbol that satisfied the
        // name check. A prelude free fn declared inside a class is shimmed
        // (and mangled) receiver-free, so check it against that shape.
        let (matched, free_shape) = if prelude_satisfied {
            (&free_style, true)
        } else {
            match expected_symbols.first() {
                Some(s) => (s, false),
                None => continue,
            }
        };
        if let Some(sig) = rust_symbols.get(matched) {
            if let Some(issue) = arity_issue(nref, matched, sig, free_shape, axle_file) {
                issues.push(issue);
            }
        }
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(BuildError::from(issues.join("\n")))
    }
}

/// Compare the receiver + user arity the `.axle` declaration implies
/// against the Rust shim's real arity (its declared params minus any
/// `*mut AxleException` placeholder codegen omits at the call site).
///
/// A mismatch means the shim and the instance-dispatch ABI disagree —
/// classically an instance method whose shim forgot the prepended
/// `handle : i64` receiver: it links fine, then reads the handle as its
/// first user argument and aborts on the first call. `free_shape` marks a
/// prelude free function declared inside a class but mangled/shimmed
/// without a receiver. Returns `Some(message)` on mismatch, else `None`.
fn arity_issue(
    nref: &NativeFnRef,
    symbol: &str,
    sig: &RustSig,
    free_shape: bool,
    axle_file: &Path,
) -> Option<String> {
    let has_receiver = !free_shape && !nref.is_static && nref.class.is_some();
    let expected = nref.user_param_count + usize::from(has_receiver);
    let actual = sig.param_count.saturating_sub(sig.exc_ptr_count);
    if actual == expected {
        return None;
    }
    let where_ = match &nref.class {
        Some((cls, _)) => format!("method `{}.{}`", cls, nref.method),
        None => format!("free function `{}`", nref.method),
    };
    Some(format!(
        "native {} in `{}`: Rust shim `{}` takes {} non-error arg(s) but the \
         declaration implies {} ({} user param(s){}) — an instance method's \
         shim must take the `handle : i64` receiver as its first parameter",
        where_,
        axle_file.display(),
        symbol,
        actual,
        expected,
        nref.user_param_count,
        if has_receiver {
            " + handle receiver"
        } else {
            ""
        },
    ))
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
        Some(cls) => stdlib_symbol::mangle_method(module_path, cls, method),
        None => stdlib_symbol::mangle(module_path, method),
    }
}

struct NativeFnRef {
    /// `Some((class_name, generic_arity))` for methods, `None` for
    /// free functions. `generic_arity` is the class's `<T, ...>`
    /// parameter count — 0 for non-generic classes; a non-zero arity
    /// selects the per-mono-dim symbol mangling in `validate_coherence`.
    class: Option<(String, usize)>,
    method: String,
    /// `static fn` (or a free function): no `self`/handle receiver is
    /// prepended at the call site, so the Rust shim takes no receiver.
    is_static: bool,
    /// Count of user-visible parameters from the `.axle` declaration —
    /// the receiver is NOT included (instance dispatch prepends it).
    user_param_count: usize,
}

/// Return `true` if a declaration carries a `@link_name("symbol")`
/// annotation — those declarations resolve to a direct linker symbol
/// (libc, libm, …) and do not require a matching Rust `#[axle_native]`
/// export. The coherence check skips them.
fn has_link_name_attr(decl: &axle_ast::Declaration) -> bool {
    decl.annotations.iter().any(|a| a.name == "link_name")
}

/// Collect every `extern "C" fn` in an `.axle` file using the real
/// `axle_parser`. Running the real parser rather than a regex walker costs
/// a parse per module, which is small beside the sema + codegen that follow
/// it — and it is the only way the scan and the compiler agree on what a
/// declaration is.
///
/// Returns `Err` when the source fails to lex or parse: a malformed
/// `.axle` file would otherwise yield zero native declarations and
/// pass `validate_coherence` silently (all FFI checks would be skipped),
/// leaving the broken module undetected until link time.
fn collect_axle_native_names(text: &str) -> Result<Vec<NativeFnRef>, String> {
    let tokens =
        axle_lexer::tokenize(text).map_err(|e| format!("lex error in .axle source: {:?}", e))?;
    let program = axle_parser::parse(tokens)
        .map_err(|errs| format!("parse error(s) in .axle source: {} error(s)", errs.len()))?;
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
            DeclarationKind::Function(f)
                if matches!(f.extern_link, Some(ExternLink::Import(_))) =>
            {
                out.push(NativeFnRef {
                    class: None,
                    method: f.name.clone(),
                    is_static: f.is_static,
                    user_param_count: f.params.len(),
                });
            }
            // Both kinds that carry a class body: an `extern "C"` method an
            // `exception` declares needs the same Rust `#[axle_native]` export,
            // and matching one variant is how this check silently stops seeing
            // the other.
            DeclarationKind::Class(c) => {
                collect_class_methods(&mut out, &c.name, c.generic_params.len(), &c.members);
            }
            DeclarationKind::Exception(e) => {
                collect_class_methods(&mut out, &e.name, e.generic_params.len(), &e.members);
            }
            // Named rather than `_`, for the reason the two arms above exist:
            // a kind that grows a class body must break this match, not fall
            // silently into a catch-all. `Function` is listed because the
            // guarded arm above covers only the `extern "C"` import shape; a
            // plain function declaration reaches here.
            DeclarationKind::Function(_)
            | DeclarationKind::Variable(_)
            | DeclarationKind::Struct(_)
            | DeclarationKind::Trait(_)
            | DeclarationKind::Enum(_)
            | DeclarationKind::TypeAlias(_)
            | DeclarationKind::Use(_) => {}
        }
    }
    Ok(out)
}

/// Every `extern "C" fn` of a class body, as the refs the Rust side must
/// match one-for-one. `arity` is the body's `<T, …>` parameter count, which
/// selects the per-mono-dim symbol mangling.
fn collect_class_methods(
    out: &mut Vec<NativeFnRef>,
    class: &str,
    arity: usize,
    members: &[ClassMember],
) {
    for m in members {
        let ClassMember::Method(fd) = m else {
            continue;
        };
        if !matches!(fd.extern_link, Some(ExternLink::Import(_))) {
            continue;
        }
        // A leading `self` / `mut self` receiver (the parser's `self`-named,
        // `Inferred` sentinel) is NOT a user param — the handle-based instance
        // ABI prepends `handle : i64`, not the `self` pointer.
        let has_self = fd
            .params
            .first()
            .is_some_and(|p| p.name == "self" && matches!(p.param_type, AxleType::Inferred));
        out.push(NativeFnRef {
            class: Some((class.to_string(), arity)),
            method: fd.name.clone(),
            is_static: fd.is_static,
            user_param_count: fd.params.len() - usize::from(has_self),
        });
    }
}

/// One `extern "C" fn` declaration recovered from an `.axle` file.
#[cfg(test)]
mod tests {
    use super::*;

    /// Happy path: a valid `.axle` snippet with one `extern "C" fn` is parsed
    /// and yields the expected `NativeFnRef`.
    #[test]
    fn test_collect_axle_native_names_valid_source_returns_entries() {
        let src = "class Foo { extern \"C\" fn bar() : void; }";
        let result = collect_axle_native_names(src);
        assert!(result.is_ok(), "expected Ok but got: {:?}", result.err());
        let refs = result.unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].method, "bar");
        assert!(matches!(&refs[0].class, Some((cls, _)) if cls == "Foo"));
    }

    /// An `exception` carries a class body too, so an `extern "C" fn` it
    /// declares needs the same Rust `#[axle_native]` export a class's does.
    /// Without the exception arm the ref never reaches `validate_coherence`:
    /// the check sees fewer signatures than the `.axle` surface declares and
    /// the divergence surfaces at link time instead of here.
    #[test]
    fn test_collect_axle_native_names_exception_body_yields_entries() {
        let src = "exception Foo : RuntimeException { extern \"C\" fn bar() : void; }";
        let result = collect_axle_native_names(src);
        assert!(result.is_ok(), "expected Ok but got: {:?}", result.err());
        let refs = result.unwrap();
        assert_eq!(
            refs.len(),
            1,
            "an exception's extern fn must be collected like a class's"
        );
        assert_eq!(refs[0].method, "bar");
        assert!(matches!(&refs[0].class, Some((cls, _)) if cls == "Foo"));
    }

    /// The non-vacuity half of the test above: an exception body with no
    /// `extern "C" fn` yields nothing, so that assertion is about the arm
    /// rather than about every exception being collected.
    #[test]
    fn test_collect_axle_native_names_exception_without_extern_yields_none() {
        let refs = collect_axle_native_names("exception Empty : RuntimeException {}")
            .expect("a body with no extern fn parses");
        assert!(refs.is_empty(), "no extern fn, no native ref");
    }

    /// Error path: a malformed `.axle` source must propagate the parse
    /// failure as `Err` instead of silently returning an empty `Vec`: an
    /// empty one makes `validate_coherence` see zero native fns and pass
    /// vacuously, hiding any FFI coherence problem.
    #[test]
    fn test_collect_axle_native_names_malformed_source_returns_err() {
        // Deliberately broken Axle — unclosed brace.
        let src = "class Broken { extern \"C\" fn oops() : void;";
        let result = collect_axle_native_names(src);
        assert!(
            result.is_err(),
            "expected Err on malformed source but got Ok"
        );
    }

    /// An instance method whose Rust shim forgot the prepended `handle`
    /// receiver must be flagged — this is the HttpClient async-method
    /// crash class (links fine, aborts on first call).
    #[test]
    fn test_arity_issue_instance_method_missing_receiver_is_flagged() {
        let nref = NativeFnRef {
            class: Some(("HttpClient".into(), 0)),
            method: "getAsync".into(),
            is_static: false,
            user_param_count: 1,
        };
        // Buggy shim: (url, *mut AxleException) — 1 non-error arg, no handle.
        let buggy = RustSig {
            param_count: 2,
            exc_ptr_count: 1,
        };
        assert!(arity_issue(&nref, "sym", &buggy, false, Path::new("net.axle")).is_some());
        // Correct shim: (handle, url, *mut AxleException) — 2 non-error args.
        let correct = RustSig {
            param_count: 3,
            exc_ptr_count: 1,
        };
        assert!(arity_issue(&nref, "sym", &correct, false, Path::new("net.axle")).is_none());
    }

    /// A `static fn` (and the prelude free-shape) takes no receiver, so a
    /// receiver-free shim of the same user arity is correct, not a mismatch.
    #[test]
    fn test_arity_issue_static_takes_no_receiver() {
        let static_m = NativeFnRef {
            class: Some(("HttpClient".into(), 0)),
            method: "getAsync".into(),
            is_static: true,
            user_param_count: 1,
        };
        let shim = RustSig {
            param_count: 2,
            exc_ptr_count: 1,
        }; // (url, *mut AxleException)
        assert!(arity_issue(&static_m, "sym", &shim, false, Path::new("net.axle")).is_none());
    }
}
