//! IR-text guard: a native `libc_malloc` / `free` binding and codegen's own
//! allocator share one declaration of the external symbol, carrying the
//! catalogue row's attributes and none of the binding's parameter facts.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const MALLOC_SAMPLE: &str =
    "tests/samples/compile_pass/ffi/libc_malloc_import_shares_the_malloc_symbol.axle";

#[test]
fn test_imported_libc_malloc_does_not_shadow_the_catalogued_malloc_declaration() {
    let ir = emit_ir_raw(&workspace_root().join(MALLOC_SAMPLE), OptLevel::O0)
        .unwrap_or_else(|e| panic!("O0 raw emit of {MALLOC_SAMPLE}: {e}"));

    let malloc_declares: Vec<&str> = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("declare") && l.contains("@malloc("))
        .collect();
    assert_eq!(
        malloc_declares.len(),
        1,
        "the native `libc_malloc` import and the array allocator's own \
         `declare_runtime` call must resolve to one shared declaration, not \
         a second `@malloc` of their own:\n{ir}"
    );
    let decl = with_attribute_group(&ir, malloc_declares[0]);
    for attr in [
        "noalias",
        "allocsize(",
        "allockind(\"alloc,uninitialized\")",
        "\"alloc-family\"=\"malloc\"",
    ] {
        assert!(
            decl.contains(attr),
            "the sole `@malloc` declaration must carry `{attr}` — a native \
             FFI import that happens to run first must not settle for the \
             bare signature and leave the allocator row's attributes off \
             every allocation in the program:\n{decl}"
        );
    }
}

/// `declare` plus the function attributes LLVM prints apart, in the
/// `attributes #N = { … }` group the line names.
fn with_attribute_group(ir: &str, declare: &str) -> String {
    let group = declare
        .split_whitespace()
        .find(|token| token.starts_with('#'))
        .and_then(|id| {
            let header = format!("attributes {id} = ");
            ir.lines()
                .find_map(|l| l.trim().strip_prefix(header.as_str()))
        })
        .unwrap_or_default();
    format!("{declare} {group}")
}

const FREE_SAMPLE: &str =
    "tests/samples/compile_pass/ffi/native_free_binding_keeps_free_param_unconstrained.axle";

/// `nonnull` on the shared `@free` would let LLVM fold a null-guarded free away.
#[test]
fn test_a_native_free_binding_does_not_constrain_the_shared_free_declaration() {
    let ir = emit_ir_raw(&workspace_root().join(FREE_SAMPLE), OptLevel::O0)
        .unwrap_or_else(|e| panic!("O0 raw emit of {FREE_SAMPLE}: {e}"));

    let free_declares: Vec<&str> = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("declare") && l.contains("@free("))
        .collect();
    assert_eq!(
        free_declares.len(),
        1,
        "one native binding of `free` must not mint a second declaration:\n{ir}"
    );
    let decl = with_attribute_group(&ir, free_declares[0]);
    assert!(
        !decl.contains("nonnull") && !decl.contains("dereferenceable"),
        "a binding's own `own Foo` parameter must not constrain the ONE \
         `@free` every allocator teardown in the program calls with a \
         possibly-null pointer:\n{decl}"
    );
}

const STRLEN_SAMPLE: &str =
    "tests/samples/compile_pass/ffi/two_strlen_bindings_share_one_declaration.axle";

/// Each binding alone would stamp its parameter `noundef`; the one `@strlen`
/// both call must carry neither binding's parameter claims, whichever is
/// declared first.
#[test]
fn test_two_native_bindings_of_one_symbol_leave_its_parameters_unconstrained() {
    let ir = emit_ir_raw(&workspace_root().join(STRLEN_SAMPLE), OptLevel::O0)
        .unwrap_or_else(|e| panic!("O0 raw emit of {STRLEN_SAMPLE}: {e}"));

    let strlen_declares: Vec<&str> = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("declare") && l.contains("@strlen("))
        .collect();
    assert_eq!(
        strlen_declares.len(),
        1,
        "two bindings of `strlen` must share one declaration:\n{ir}"
    );
    let decl = with_attribute_group(&ir, strlen_declares[0]);
    assert!(
        !decl.contains("noundef") && !decl.contains("nonnull"),
        "the shared `@strlen` must not carry one binding's parameter claims:\n{decl}"
    );
}
