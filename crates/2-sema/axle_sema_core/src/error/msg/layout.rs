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
        "A lambda cannot become a C function pointer",
        label = "captures variables",
        hint = "Declare the callback as a top-level `fn`, and pass the data it \
                needs through its parameters or a global it reads. A C function \
                pointer holds only a code address."
    );

    def_error!(
        not_a_c_function_pointer_not_named() = E0748,
        "Only a named `fn` can become a C function pointer",
        label = "not a named function",
        hint = "Pass the `fn` itself, by its name, at the call site."
    );

    def_error!(
        not_a_c_function_pointer_throws(name: &str) = E0748,
        "`{name}` can throw, so it cannot become a C function pointer",
        hint = "Catch the exception inside `{name}`, and report the failure through \
                its return value."
    );

    def_error!(
        not_a_c_function_pointer_async(name: &str) = E0748,
        "`{name}` is `async`, so it cannot become a C function pointer",
        hint = "Wrap `{name}` in an ordinary `fn` that starts the work with `spawn`."
    );

    def_error!(
        extern_field_not_c_representable(field: &str, ty: &str) = E0749,
        "Field `{field}` has type `{ty}`, which has no C representation",
        label = "no C representation",
        hint = "Use a primitive, a `ptr`, a fixed-size array of those, or another \
                `extern \"C\"` record. A `string`, a class, a `Shared<T>` or a trait \
                object is managed by the Axle runtime, so C cannot read it."
    );

    def_error!(
        extern_class_is_inherited(class: &str, subclass: &str) = E0750,
        "`extern \"C\" class {class}` cannot be inherited from, but `{subclass}` extends it",
        label = "extends `{class}`",
        hint = "Declare `{class}` as an `extern \"C\" struct`, or remove the \
                inheritance. A class with a subclass carries an extra leading word, \
                which shifts every later field."
    );

    def_error!(
        packed_without_extern(name: &str) = E0751,
        "`@layout(packed)` on `{name}`, which is not an `extern \"<abi>\"` record",
        label = "not an `extern` record",
        hint = "Add the `extern \"C\"` marker if this type crosses the boundary, or \
                remove `@layout(packed)`. Padding matters only to code outside the \
                program that reads the bytes."
    );

    def_error!(
        export_signature_not_c_representable(func: &str, what: &str, ty: &str) = E0753,
        "Exported `{func}` names `{ty}` in its {what}, which has no C representation",
        hint = "Pass primitives, `ptr` values and `extern \"C\"` records across the \
                boundary, and convert Axle-managed values to them on the Axle side. \
                The foreign caller cannot build or read those values."
    );

    def_error!(
        catalogued_binding_arity(func: &str, symbol: &str, written: usize, expected: usize) = E0764,
        "`{func}` binds `{symbol}` with {written} parameters, but `{symbol}` takes {expected}",
        hint = "Declare `{symbol}` with the {expected} parameters the runtime gives it. \
                A binding with another signature cannot be linked."
    );

    def_error!(
        catalogued_binding_param(
            func: &str,
            symbol: &str,
            index: usize,
            ty: &str,
            expected: &str
        ) = E0764,
        "`{func}` passes `{ty}` as parameter {index} of `{symbol}`, but `{symbol}` takes {expected}",
        hint = "Declare parameter {index} of `{symbol}` as {expected}. A binding with \
                another signature cannot be linked."
    );

    def_error!(
        catalogued_binding_return(func: &str, symbol: &str, ty: &str, expected: &str) = E0764,
        "`{func}` reads `{ty}` back from `{symbol}`, but `{symbol}` returns {expected}",
        hint = "Declare the return type of `{func}` as {expected}. A binding with \
                another signature cannot be linked."
    );

    def_error!(
        duplicate_native_symbol(func: &str, symbol: &str, first: &str) = E0778,
        "`{func}` binds the C symbol `{symbol}`, which `{first}` already binds",
        label = "second binding of `{symbol}`",
        hint = "Declare `{symbol}` once, and call it through that declaration. The \
                linker resolves each C symbol once, so a second binding names nothing \
                it provides."
    );

    def_error!(
        export_passes_record_by_value(func: &str, what: &str, ty: &str) = E0753,
        "Exported `{func}` passes `{ty}` by value in its {what}, which C does not accept",
        hint = "Take a `ptr<{ty}>` instead, and read its fields inside an `unsafe` \
                block. Axle passes records through a pointer, and C passes them in \
                registers, so a by-value record would be read from the wrong bytes."
    );

    def_error!(
        layout_not_promised(op: &str, ty: &str) = E0752,
        "`{op}` needs a promised layout, but `{ty}` does not have one",
        label = "no promised layout",
        hint = "Declare `{ty}` as an `extern \"C\"` struct to fix its layout. Only a \
                fixed layout gives its size and offsets a value you can rely on."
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
