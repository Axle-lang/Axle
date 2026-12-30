//! Member-access / call-site diagnostics — method / field lookup,
//! visibility, namespace resolution, callability, `self` placement,
//! `is` operator domain.

use axle_common::Visibility;
use axle_diagnostics::Span;
use axle_hir_core::positions::FieldIndex;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

/// `count` with its noun: `1 argument`, `3 arguments`.
pub(super) fn counted_arguments(count: usize) -> String {
    counted(count, "argument")
}

/// `1 value`, `3 values`: a count and the noun it counts.
pub(super) fn counted(count: usize, noun: &str) -> String {
    match count {
        1 => format!("1 {noun}"),
        _ => format!("{count} {noun}s"),
    }
}

impl SemanticError {
    def_error!(
        method_not_found(type_name: &str, method: &str) = E0015,
        "`{type_name}` has no method `{method}`",
        label = "no such method",
        hint = "Check the spelling of `{method}`, or declare it on `{type_name}`."
    );

    def_error!(
        field_not_found(type_name: &str, field: &str) = E0016,
        "`{type_name}` has no field `{field}`",
        label = "no such field",
        hint = "Check the spelling of `{field}`, or declare it on `{type_name}`."
    );

    def_error!(
        field_on_nullable_receiver(field: &str, ty: &str) = E0001,
        "Cannot access field `{field}` of a value of type `{ty}` that may be `null` here",
        label = "may be `null` at this point",
        hint = "Check it first with `if (x != null) {{ x.{field} }}`, read it with \
                `x?.{field}` (which gives `null` when `x` is `null`), or give a fallback \
                with `(x ?? fallback).{field}`."
    );

    def_error!(
        index_on_non_indexable(ty: &str) = E0001,
        "Cannot index a value of type `{ty}`",
        label = "indexed here",
        hint = "`x[i]` reads an element of an array (`T[]`, `T[N]`), of a `ptr<T>` \
                inside `unsafe`, or a lane of a SIMD vector. For a `string`, read a \
                byte with `s.byteAt(i)`."
    );

    def_error!(
        index_on_nullable_receiver(ty: &str) = E0001,
        "Cannot index a value of type `{ty}` that may be `null` here",
        label = "may be `null` at this point",
        hint = "Check it first with `if (x != null) {{ x[i] }}`, or give a fallback \
                with `(x ?? fallback)[i]`."
    );

    def_error!(
        method_on_nullable_receiver(method: &str, ty: &str) = E0001,
        "Cannot call method `{method}` on a value of type `{ty}` that may be `null` here",
        label = "may be `null` at this point",
        hint = "Check it first with `if (x != null) {{ x.{method}() }}`, call it with \
                `x?.{method}()` (which gives `null` when `x` is `null`), or give a \
                fallback with `(x ?? fallback).{method}()`."
    );

    def_error!(
        undefined_namespace(ns: &str) = E0017,
        "No type or module named `{ns}` is in scope",
        label = "not a namespace or type in scope",
        hint = "Check the spelling of `{ns}`, or `use` the module that declares it."
    );

    def_error!(
        ambiguous_stdlib_enum(name: &str) = E0017,
        "Several standard modules declare an enum `{name}`",
        label = "ambiguous name",
        hint = "This is a compiler bug, not a mistake in your program: report it with the \
                program that triggered it."
    );

    def_error!(
        qualified_path_unsupported(path: &str) = E0017,
        "Module-qualified path `{path}` is not supported here",
        label = "module qualifier used here",
        hint = "Write the name alone, without its module: `Color::Red`, not \
                `module::Color::Red`."
    );

    def_error!(
        tuple_access_on_non_tuple(found: &str) = E0001,
        "A numbered element such as `.0` needs a tuple, but this value has type `{found}`",
        label = "numbered element read here",
        hint = "Read a named field with `value.name`, or use a tuple value here."
    );

    /// E0016: `t.5` on a tuple of fewer elements.
    pub fn tuple_index_out_of_bounds(index: FieldIndex, arity: usize, span: Span) -> Self {
        Self::new(
            ErrorCode::E0016,
            format!(
                "This tuple has no element `.{index}`: it has {}",
                counted(arity, "element")
            ),
            span,
        )
        .with_primary_label("no such element")
        .with_hint("Elements are numbered from `.0`, so the last one is one less than the count.")
    }

    /// E0004: a field whose marker does not reach this place.
    pub fn field_not_visible(field: &str, owner: &str, visibility: Visibility, span: Span) -> Self {
        Self::member_not_visible(field, &format!("{field} : …"), owner, visibility, span)
    }

    /// E0004: a method whose marker does not reach this place.
    pub fn method_not_visible(
        method: &str,
        owner: &str,
        visibility: Visibility,
        span: Span,
    ) -> Self {
        Self::member_not_visible(method, &format!("fn {method}(…)"), owner, visibility, span)
    }

    /// The one wording of both. It says who may use `member`, and shows
    /// `declaration` with the marker that opens it, because an absent marker has
    /// no word of its own to quote.
    fn member_not_visible(
        member: &str,
        declaration: &str,
        owner: &str,
        visibility: Visibility,
        span: Span,
    ) -> Self {
        let message = match visibility {
            Visibility::Private => format!("`{member}` is private to `{owner}`"),
            Visibility::Derived => {
                format!("`{member}` can be used only in `{owner}` and the classes that extend it")
            }
            Visibility::File => {
                format!("`{member}` can be used only in the file that declares `{owner}`")
            }
            Visibility::Crate | Visibility::Public => {
                format!("`{member}` can be used only in the crate that declares `{owner}`")
            }
        };
        let narrower = match visibility {
            Visibility::Private => {
                ". `pub(derived)`, `pub(file)` and `pub(crate)` open it to fewer places"
            }
            Visibility::Derived | Visibility::File => ", or `pub(crate)` to stay inside the crate",
            Visibility::Crate | Visibility::Public => "",
        };
        Self::new(ErrorCode::E0004, message, span)
            .with_primary_label("not allowed from here")
            .with_hint(format!(
                "Write `pub {declaration}` in `{owner}` to open it everywhere{narrower}."
            ))
    }

    def_error!(
        visibility_on_internal_method(method: &str) = E0004,
        "`{method}` cannot be `pub`: names that start with `__` belong to the compiler",
        label = "visibility marker on a `__` name",
        hint = "Rename the method without `__`, or remove the `pub`."
    );

    /// Callee expression is not callable (not a function, method,
    /// or builtin).
    pub fn callee_not_callable(span: Span) -> Self {
        Self::new(ErrorCode::E0018, "This expression is not callable: only functions, methods and builtins can be called", span)
            .with_primary_label("value called here")
            .with_hint("Call a function, a method or a builtin here, such as `name(…)`, or remove the parentheses.")
    }

    /// `self` outside a class method body.
    pub fn self_outside_class(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "`self` is used outside a class method",
            span,
        )
        .with_primary_label("`self` used here")
        .with_hint("`self` is the object a method is called on. Move this code into a method, or use a variable.")
    }

    /// `self` in the body of a class function that declared no receiver.
    ///
    /// A method only has a receiver when it declares one — `fn area(self)`.
    /// Written `fn area()`, it is an associated function called through the
    /// class, with no object to bind `self` to.
    pub fn self_in_receiverless_method(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "`self` is used in a method that does not take it",
            span,
        )
        .with_primary_label("`self` used here")
        .with_hint("Add it to the declaration: `fn name(self, …)`.")
    }

    def_error!(
        is_op_non_user_type(found: &str) = E0001,
        "`is` and `!is` can only test against a class or struct type, but this is `{found}`",
        label = "not a class or struct",
        hint = "Name a class or struct after `is`, such as `value is Point`."
    );

    /// E0006 with no declaration to show: a builtin, a function value.
    pub fn wrong_argument_count(expected: usize, found: usize, span: Span) -> Self {
        let expected = counted_arguments(expected);
        Self::new(
            ErrorCode::E0006,
            format!("This call needs {expected}, but passes {found}"),
            span,
        )
        .with_primary_label(format!("{} here", counted_arguments(found)))
        .with_hint(format!("Pass exactly {expected}."))
    }

    /// E0006 for a callee that has a declaration: `parameters` is its list as
    /// written there, without the receiver, which no call passes.
    pub fn argument_count_mismatch(
        callee: &str,
        parameters: &[String],
        found: usize,
        span: Span,
    ) -> Self {
        let expected = match parameters.len() {
            0 => "no argument".to_string(),
            count => counted_arguments(count),
        };
        Self::new(
            ErrorCode::E0006,
            format!("`{callee}` takes {expected}, but this call passes {found}"),
            span,
        )
        .with_primary_label(format!("{} here", counted_arguments(found)))
        .with_hint(match parameters.is_empty() {
            true => format!("Write `{callee}()`."),
            false => format!("It is declared `{callee}({})`.", parameters.join(", ")),
        })
    }

    def_error!(
        field_called_as_method(owner: &str, field: &str) = E0015,
        "`{field}` is a field of `{owner}`, not a method",
        label = "a field, called like a method",
        hint = "Remove the parentheses: `.{field}`."
    );

    def_error!(
        method_read_as_field(owner: &str, method: &str) = E0016,
        "`{method}` is a method of `{owner}`, not a field",
        label = "a method, read like a field",
        hint = "Call it: `.{method}(…)`."
    );

    def_error!(
        method_on_type_parameter(param: &str, method: &str) = E0015,
        "`{method}` cannot be called on a value of type `{param}`, a type parameter",
        label = "`{param}` can be any type here",
        hint = "In a generic class, give `{param}` a bound whose trait has `{method}`: \
                `class C<{param} : Trait>`. In a function, take the trait itself as \
                the parameter type: `x : Trait`."
    );

    def_error!(
        type_has_no_fields(ty: &str, field: &str) = E0016,
        "`{ty}` has no fields, so `.{field}` does not exist",
        label = "field used here",
        hint = "Only a struct, a class and an exception have fields. Check the value before the `.`."
    );

    def_error!(
        value_is_not_a_function(name: &str, ty: &str) = E0018,
        "`{name}` has type `{ty}`, which is not a function",
        label = "called like a function",
        hint = "Remove the parentheses, or call a function."
    );

    def_error!(
        class_called_without_new(name: &str) = E0018,
        "`{name}` is a class, and an object is created with `new`",
        label = "`new` is missing",
        hint = "Write `new {name}(…)`."
    );

    def_error!(
        struct_called(name: &str) = E0018,
        "`{name}` is a struct, and a struct is built with braces",
        label = "called like a function",
        hint = "Write `{name} {{ field: value }}`, with every field of `{name}`."
    );

    def_error!(
        print_unrenderable_type(ty: &str) = E0775,
        "A `{ty}` cannot be printed",
        label = "value printed here",
        hint = "A struct, an enum, a fixed-size array, a tuple and a function have no \
                text form. Print the fields one by one, such as `p.x`, or write a \
                `toString()` method and print what it returns."
    );

    def_error!(
        argument_name_mismatch(position: usize, written: &str, declared: &str) = E0745,
        "Argument {position} is named `{written}`, but parameter {position} is `{declared}`",
        label = "named here",
        hint = "Write the arguments in the order of the parameters, or drop the name. A \
                name says which parameter a value is for; it does not move the value."
    );

    def_error!(
        argument_name_unknown(written: &str, callee: &str) = E0745,
        "`{callee}` has no parameter named `{written}`",
        label = "no parameter has this name",
        hint = "Use the name written in the declaration of `{callee}`, or pass the value \
                without a name."
    );

    def_error!(
        argument_name_not_accepted(written: &str) = E0745,
        "This call form does not take argument names, but `{written}:` names one",
        label = "argument name written here",
        hint = "Remove `{written}:` and pass the value by its position in the call."
    );
}
