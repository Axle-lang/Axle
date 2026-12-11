//! Layout and callable-shape diagnostics — the refusals that keep a
//! *promised* representation promisable.
//!
//! An `extern "C"` record says its fields sit where that ABI puts them,
//! and `sizeof` / `offsetof` let a program write those numbers down. An
//! `extern "C"` function type says a value of it is one word a foreign
//! caller can invoke. Each message here guards one way such a promise
//! could be made and then quietly broken: a function that cannot be one
//! word (E0748), a field the other side cannot read (E0749), an inherited
//! RTTI word that shifts every offset (E0750), a `@layout(packed)` with no
//! audience (E0751), a measurement of a type nothing promised anything
//! about (E0752), an exported signature the other side cannot build or read
//! (E0753), a binding to a catalogued runtime symbol that contradicts the
//! one signature that symbol has (E0764), and two bindings of one
//! uncatalogued C symbol, which the linker resolves only once (E0778).

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        not_a_c_function_pointer_captures() = E0748,
        "a lambda cannot become a C function pointer",
        hint = "a C function pointer is one word — the code address — with \
                nowhere to carry captured bindings. Give the callback a \
                name: declare it as a top-level `fn` and pass what it \
                needed through its own parameters, or a global it reads."
    );

    def_error!(
        not_a_c_function_pointer_not_named() = E0748,
        "only a named `fn` can become a C function pointer",
        hint = "the value handed over is the function's own address, so it \
                has to be a function this program declares — not a binding, \
                a field or a call result that happens to hold one. Pass the \
                `fn` itself at the call site."
    );

    def_error!(
        not_a_c_function_pointer_throws(name: &str) = E0748,
        "`{name}` can throw, so it cannot become a C function pointer",
        hint = "the caller on the other side owns the frame the unwind would \
                cross, and it has no landing pad for one. Catch inside \
                `{name}` and report the failure through its return value."
    );

    def_error!(
        not_a_c_function_pointer_async(name: &str) = E0748,
        "`{name}` is `async`, so it cannot become a C function pointer",
        hint = "an `async fn` lowers to a state machine the runtime drives, \
                not to a body a foreign caller can invoke and wait on. Wrap \
                it in an ordinary `fn` that spawns the work."
    );

    def_error!(
        extern_field_not_c_representable(field: &str, ty: &str) = E0749,
        "field `{field}` has type `{ty}`, which has no C representation",
        hint = "an `extern \"C\"` record may hold primitives, `ptr`, fixed-size \
                arrays of those, and other `extern \"C\"` records. A `string`, a \
                class, a `Shared<T>` or a trait object is managed by the Axle \
                runtime and the other side cannot read it."
    );

    def_error!(
        extern_class_is_inherited(class: &str, subclass: &str) = E0750,
        "`extern \"C\" class {class}` cannot be inherited from, and `{subclass}` \
         extends it",
        hint = "a class with a subclass carries a leading type-id word, which \
                shifts every field after it. Declare `{class}` as an `extern \
                \"C\" struct`, or drop the inheritance."
    );

    def_error!(
        packed_without_extern(name: &str) = E0751,
        "`@layout(packed)` on `{name}`, which is not an `extern \"<abi>\"` record",
        hint = "padding is only observable to something outside the program \
                reading the bytes. Add the `extern \"C\"` marker if this type \
                crosses the boundary, or drop `@layout(packed)`."
    );

    def_error!(
        export_signature_not_c_representable(func: &str, what: &str, ty: &str) = E0753,
        "exported `{func}` names `{ty}` in its {what}, which has no C representation",
        hint = "the symbol is called from outside this program, and that \
                caller has no way to build or read an Axle-managed value. \
                Cross the boundary with primitives, `ptr`, and `extern \
                \"C\"` records; marshal on the Axle side."
    );

    def_error!(
        catalogued_binding_arity(func: &str, symbol: &str, written: usize, expected: usize) = E0764,
        "`{func}` binds `{symbol}` with {written} parameters, and `{symbol}` takes {expected}",
        hint = "`{symbol}` is a symbol the Axle runtime already declares, with \
                one signature; a binding that disagrees with it cannot be \
                linked. Declare the parameters `{symbol}` takes."
    );

    def_error!(
        catalogued_binding_param(
            func: &str,
            symbol: &str,
            index: usize,
            ty: &str,
            expected: &str
        ) = E0764,
        "`{func}` passes `{ty}` as parameter {index} of `{symbol}`, which takes {expected}",
        hint = "`{symbol}` is a symbol the Axle runtime already declares, with \
                one signature; a binding that disagrees with it cannot be \
                linked. Declare parameter {index} as {expected}."
    );

    def_error!(
        catalogued_binding_return(func: &str, symbol: &str, ty: &str, expected: &str) = E0764,
        "`{func}` reads `{ty}` back from `{symbol}`, which returns {expected}",
        hint = "`{symbol}` is a symbol the Axle runtime already declares, with \
                one signature; a binding that disagrees with it cannot be \
                linked. Declare the return as {expected}."
    );

    def_error!(
        duplicate_native_symbol(func: &str, symbol: &str, first: &str) = E0778,
        "`{func}` binds the C symbol `{symbol}`, which `{first}` already binds",
        hint = "one C symbol is one function in the linked program, so it takes \
                one declaration: the linker resolves `{symbol}` once and a \
                second binding is left under a name nothing provides. Declare \
                `{symbol}` once and call it through that binding."
    );

    def_error!(
        export_passes_record_by_value(func: &str, what: &str, ty: &str) = E0753,
        "exported `{func}` passes `{ty}` by value in its {what}, which does \
         not follow the C convention",
        hint = "Axle hands a record to a function through a pointer to the \
                caller's storage; C classifies its fields into registers. The \
                two disagree, so the callee would read the wrong bytes with \
                no diagnostic. Take a `ptr<{ty}>` instead, and dereference it \
                inside an `unsafe` block."
    );

    def_error!(
        layout_not_promised(op: &str, ty: &str) = E0752,
        "`{op}` needs a promised layout, and `{ty}` does not have one",
        hint = "the compiler arranges an ordinary type for density and is free \
                to change how. Declare `{ty}` as an `extern \"C\"` struct to fix \
                its layout, which is what makes its size and offsets a number \
                you can rely on."
    );
}

/// Secondary-label text builders for the foreign-binding family — the
/// user-facing fragment kept out of the call site so it has a single home
/// (mirrors `error::msg::types::decl_label`).
pub mod binding_label {
    /// The label rendered on the **first** declaration that already binds a
    /// symbol an `E0778` names at the second.
    pub fn first_binding(owner: &str, symbol: &str) -> String {
        format!("`{owner}` already binds `{symbol}`")
    }
}
