//! The stdlib build's fallibility crossing, tested from outside the build
//! script.
//!
//! A build script's own `#[cfg(test)]` items never execute, so the guard is
//! compiled here as well (`#[path]`, the shape
//! `tests/wait_export_method_links.rs` established). The fixtures are the
//! inverted shapes the guard exists for: a shim raising a class its declaration
//! does not name, a raise reached through a helper in a neighbouring module,
//! and a class forwarded through a helper's parameter.

#[path = "../build_modules/native_raise/mod.rs"]
mod native_raise;

use std::collections::BTreeSet;
use std::path::Path;

use native_raise::{crossing_issue, Fallibility, FallibleShim, RaisedClasses};

/// Resolve the classes of every function in `sources`, each paired with the
/// module components it occupies under the native crate.
fn fallibility(sources: &[(&[&str], &str)]) -> Fallibility {
    let parsed: Vec<(Vec<String>, syn::File)> = sources
        .iter()
        .map(|(module, text)| {
            let file = syn::parse_file(text).expect("the fixture parses");
            let module = module.iter().map(|segment| segment.to_string()).collect();
            (module, file)
        })
        .collect();
    Fallibility::of(&parsed)
}

fn single(text: &str) -> Fallibility {
    fallibility(&[(&["text"], text)])
}

fn crossing(raised: RaisedClasses, exc_ptr_count: usize, declared: &[&str]) -> Option<String> {
    let declared: Vec<String> = declared.iter().map(|class| class.to_string()).collect();
    crossing_issue(FallibleShim {
        raised: &raised,
        exc_ptr_count,
        declared: declared.as_slice(),
        description: "free function `boom`",
        symbol: "__axle_stdlib_text_boom",
        axle_file: Path::new("native/text/text.rs"),
    })
}

fn classes_of(fallibility: &Fallibility, name: &str) -> RaisedClasses {
    fallibility.classes_of(name)
}

const RAISING_SHIM: &str = "#[axle_native]
fn __axle_stdlib_text_boom(_err: *mut AxleException) {
    AxleException::raise(\"IllegalArgumentException\", \"boom\");
}";

/// The inverted fixture: the shim raises `IllegalArgumentException`, the
/// declaration names `IOException`. Non-vacuous, and still wrong — the catch a
/// caller writes for the declared class does not take the raised one.
#[test]
fn test_shim_raising_a_class_its_declaration_does_not_name_is_refused() {
    let raised = classes_of(&single(RAISING_SHIM), "__axle_stdlib_text_boom");
    assert_eq!(
        raised.classes,
        BTreeSet::from(["IllegalArgumentException".into()])
    );
    let refusal =
        crossing(raised, 1, &["IOException"]).expect("a wrong-class raise must be refused");
    assert!(
        refusal.contains("IllegalArgumentException"),
        "the refusal names the class that is missing, got: {refusal}"
    );
}

/// Control for the fixture: the declaration naming the raised class is the
/// contract the compiler reads, so the crossing accepts it.
#[test]
fn test_shim_raising_a_declared_class_is_accepted() {
    let raised = classes_of(&single(RAISING_SHIM), "__axle_stdlib_text_boom");
    assert!(crossing(raised, 1, &["IOException", "IllegalArgumentException"]).is_none());
}

/// A raise reached through a helper in a **neighbouring module** marks the
/// shim: the graph is the crate, not the file. The helper is reached by its
/// module qualifier (`refusal::raise`), the shape the socket verbs use.
#[test]
fn test_raise_through_a_sibling_module_helper_marks_the_shim() {
    let shim = "#[axle_native]
fn __axle_stdlib_net_readAsync(_handle: i64, _err: *mut AxleException) {
    refusal::raise();
}";
    let helper = "pub(crate) fn raise() {
    AxleException::io_exception(\"nope\");
}";
    let graph = fallibility(&[(&["net", "async_io"], shim), (&["net", "refusal"], helper)]);
    let raised = classes_of(&graph, "__axle_stdlib_net_readAsync");
    assert_eq!(
        raised.classes,
        BTreeSet::from(["IOException".into()]),
        "the shim calls the sibling helper, so it raises that helper's class"
    );
    assert!(crossing(raised.clone(), 1, &["IOException"]).is_none());
    let refusal = crossing(raised, 1, &[]).expect("the declaration names no class");
    assert!(refusal.contains("carries no `!` clause"), "got: {refusal}");
}

/// A helper may take the class as a parameter (`raise(err, class, msg)`); the
/// scan substitutes each call site's constant, so the shim is charged with the
/// class it actually passes rather than an unreadable one.
#[test]
fn test_class_forwarded_through_a_helper_parameter_is_resolved() {
    let source = "#[axle_native]
fn __axle_stdlib_text_boom(_err: *mut AxleException) {
    raise(_err, exception_name::PARSE_EXCEPTION, \"bad\");
}
fn raise(_err: *mut AxleException, class: &'static str, msg: &str) {
    AxleException::raise(class, msg);
}";
    let raised = classes_of(&single(source), "__axle_stdlib_text_boom");
    assert_eq!(raised.classes, BTreeSet::from(["ParseException".into()]));
    assert!(
        !raised.unknown,
        "a constant class at the call site is readable"
    );
    assert!(crossing(raised.clone(), 1, &["ParseException"]).is_none());
    assert!(crossing(raised, 1, &["IOException"]).is_some());
}

/// The byte→string bridge is a runtime door: raw bytes can carry an interior
/// NUL, so a shim that builds a string from them raises
/// `IllegalArgumentException`. The control is the trusted half — bytes taken
/// from an `AxleString` cannot hold a NUL, so the same call is not a raise.
#[test]
fn test_from_bytes_of_raw_bytes_raises_but_of_axle_string_bytes_does_not() {
    let untrusted = "#[axle_native]
fn __axle_stdlib_net_readAsync(buf: &[u8], _err: *mut AxleException) {
    let _ = AxleString::from_bytes(buf);
}";
    let raised = classes_of(&single(untrusted), "__axle_stdlib_net_readAsync");
    assert_eq!(
        raised.classes,
        BTreeSet::from(["IllegalArgumentException".into()])
    );

    let trusted = "#[axle_native]
fn __axle_stdlib_text_trim(s: AxleString, _err: *mut AxleException) {
    let _ = AxleString::from_bytes(s.as_str().trim().as_bytes());
}";
    let raised = classes_of(&single(trusted), "__axle_stdlib_text_trim");
    assert!(
        raised.classes.is_empty(),
        "an AxleString's bytes are NUL-free, so the bridge cannot raise: {raised:?}"
    );
}

/// Non-vacuity: a shim that reaches no raise stays out of the class set, so
/// the assertions above are about reachability rather than every shim being
/// marked. It is accepted under an empty declaration.
#[test]
fn test_a_shim_without_a_raise_is_not_marked() {
    let source = "#[axle_native]
fn __axle_stdlib_text_boom(_err: *mut AxleException) {
    let _ = 1;
}";
    let raised = classes_of(&single(source), "__axle_stdlib_text_boom");
    assert!(raised.classes.is_empty() && !raised.unknown);
    assert!(crossing(raised, 1, &[]).is_none());
}

/// A raise whose class the build cannot read (`raise(class_var, …)`) is
/// refused rather than accepted as "no class": a declaration cannot be checked
/// against an incomplete set, and silence is how a wrong class survives.
#[test]
fn test_a_raise_with_an_unreadable_class_is_refused() {
    let source = "#[axle_native]
fn __axle_stdlib_text_boom(class: &'static str, _err: *mut AxleException) {
    AxleException::raise(class, \"boom\");
}";
    let raised = classes_of(&single(source), "__axle_stdlib_text_boom");
    assert!(raised.unknown);
    let refusal = crossing(raised, 1, &["IOException"])
        .expect("an unreadable class cannot satisfy a declaration");
    assert!(refusal.contains("cannot determine"), "got: {refusal}");
}

/// The fixpoint's unreadable-class path: a helper forwards the class it was
/// handed, and the call site passes no constant. Charging the shim with
/// nothing would accept it and unwrapping would panic; the scan cannot name
/// the class, so it is unknown and the crossing refuses.
#[test]
fn test_a_forwarded_class_with_no_constant_at_the_call_site_is_refused() {
    let source = "#[axle_native]
fn __axle_stdlib_text_boom(_err: *mut AxleException) {
    raise(_err, pick_class(), \"bad\");
}
fn raise(_err: *mut AxleException, class: &'static str, msg: &str) {
    AxleException::raise(class, msg);
}";
    let raised = classes_of(&single(source), "__axle_stdlib_text_boom");
    assert!(
        raised.unknown,
        "a forwarded class no call site names is unreadable"
    );
    let refusal = crossing(raised, 1, &["IOException"])
        .expect("an unreadable class cannot satisfy a declaration");
    assert!(refusal.contains("cannot determine"), "got: {refusal}");
}

/// The real tree, beside the hand-built fixtures: a shim written here only
/// proves agreement with the model of the scan. The shipped socket read
/// materialises an `AxleString` from raw peer bytes, so the analysis must
/// charge it both the transport class and the byte bridge's class — and the
/// whole native crate tree must parse for the crossing to have anything to say.
#[test]
fn test_the_shipped_native_tree_charges_read_async_both_classes() {
    let native = Path::new(env!("CARGO_MANIFEST_DIR")).join("native");
    let (fallibility, issues) = native_raise::load_fallibility(&native);
    assert!(issues.is_empty(), "the native tree must parse: {issues:?}");
    let raised = fallibility.classes_of("__axle_stdlib_net_Socket_readAsync");
    assert!(
        raised.classes.contains("IOException")
            && raised.classes.contains("IllegalArgumentException"),
        "readAsync raises both the transport class and the byte bridge's, got: {raised:?}"
    );
}

/// The placeholder is the other half: a raising shim without the
/// codegen-omitted `*mut AxleException` is refused even when the declaration
/// names its class.
#[test]
fn test_raising_shim_without_exception_ptr_is_refused() {
    let raised = classes_of(&single(RAISING_SHIM), "__axle_stdlib_text_boom");
    let refusal = crossing(raised, 0, &["IllegalArgumentException"])
        .expect("a raising shim must carry the error placeholder");
    assert!(
        refusal.contains("*mut AxleException"),
        "the refusal names the missing placeholder, got: {refusal}"
    );
}
