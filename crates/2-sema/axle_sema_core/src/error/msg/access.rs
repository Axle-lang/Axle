//! Member-access / call-site diagnostics — method / field lookup,
//! visibility, namespace resolution, callability, `self` placement,
//! `is` operator domain.

use axle_common::Visibility;
use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

impl SemanticError {
    def_error!(
        method_not_found(type_name: &str, method: &str) = E0015,
        "Method `{method}` not found on type `{type_name}`",
        label = "method called here",
        hint = "Check the spelling of `{method}`, or declare it on `{type_name}`."
    );

    def_error!(
        field_not_found(type_name: &str, field: &str) = E0016,
        "Field `{field}` not found on type `{type_name}`",
        label = "field used here",
        hint = "Check the spelling of `{field}`, or declare it on `{type_name}`."
    );

    def_error!(
        field_on_nullable_receiver(field: &str, ty: &str) = E0001,
        "Cannot access field `{field}` of a value of type `{ty}` that may be `null` here",
        label = "may be `null` at this point",
        hint = "Use the safe-navigation operator `?.{field}` to short-\
                circuit on null, narrow first with `if (x != null) \
                {{ x.{field} }}`, or coalesce a fallback with \
                `(x ?? fallback).{field}`."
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
        hint = "Use the safe-navigation operator `?.{method}()` to short-\
                circuit on null, narrow first with `if (x != null) \
                {{ x.{method}() }}`, or coalesce a fallback with \
                `(x ?? fallback).{method}()`."
    );

    def_error!(
        undefined_namespace(ns: &str) = E0017,
        "Undefined namespace or type: `{ns}`",
        label = "not a namespace or type in scope",
        hint = "Check the spelling of `{ns}`, or `use` the module that declares it."
    );

    def_error!(
        ambiguous_stdlib_enum(name: &str) = E0017,
        "Enum `{name}` is ambiguous: more than one stdlib module declares an \
         enum with this name, so a bare `{name}::…` reference cannot pick one",
        label = "ambiguous reference here",
        hint = "This is a stdlib-internal name collision; report it. Enum \
                names are expected to be unique across stdlib modules."
    );

    def_error!(
        qualified_path_unsupported(path: &str) = E0017,
        "Module-qualified path `{path}` is not supported here",
        label = "module qualifier used here",
        hint = "Reference the enum or type by its own name (`Color::Red`), \
                not through a module qualifier (`module::Color::Red`) — \
                stdlib and sibling-module names resolve without the module \
                prefix."
    );

    def_error!(
        tuple_access_on_non_tuple(found: &str) = E0001,
        "A numbered element such as `.0` needs a tuple, but this value has type `{found}`",
        label = "numbered element read here",
        hint = "Read a named field with `value.name`, or use a tuple value here."
    );

    def_error!(
        tuple_index_out_of_bounds(index: u32, arity: usize) = E0016,
        "Tuple index `{index}` is out of range: this tuple has {arity} element(s)",
        label = "index out of range here",
        hint = "Use an index below {arity}, the number of elements in the tuple."
    );

    /// E0004 - visibility violation on a field access: the marker on the
    /// declaration does not reach the site.
    ///
    /// The message names the rung the field sits at and who that rung
    /// admits, and the hint names the markers that widen it. A reader who
    /// is refused needs to know what to write, and the ladder is short
    /// enough to say so exactly rather than in general.
    pub fn field_not_visible(field: &str, owner: &str, visibility: Visibility, span: Span) -> Self {
        let admits = match visibility {
            Visibility::Private => format!("only `{owner}` itself reaches it"),
            Visibility::Derived => {
                format!("only `{owner}` and the types deriving from it reach it")
            }
            Visibility::File => format!("only the file declaring `{owner}` reaches it"),
            Visibility::Crate => format!("only the crate declaring `{owner}` reaches it"),
            // Nothing is refused at the top rung; the arm keeps the match
            // exhaustive so a new rung cannot arrive unworded.
            Visibility::Public => String::from("it is visible everywhere"),
        };
        let wider = match visibility {
            Visibility::Private => "`pub(derived)`, `pub(file)`, `pub(crate)` or `pub`",
            Visibility::Derived | Visibility::File => "`pub(crate)` or `pub`",
            Visibility::Crate | Visibility::Public => "`pub`",
        };
        Self::new(
            ErrorCode::E0004,
            format!("Cannot access field `{field}` of `{owner}`: it is {visibility}, so {admits}."),
            span,
        )
        .with_primary_label("field accessed here")
        .with_hint(format!("Mark it {wider} on its declaration to widen it."))
    }

    def_error!(
        visibility_on_internal_method(method: &str) = E0004,
        "`{method}` cannot carry a visibility marker, because a `__` prefix is reserved for the compiler's own names",
        label = "visibility marker on a `__` name",
        hint = "Drop the `__` prefix to publish the method, or drop the marker to keep \
                it internal. The `__` prefix is reserved for names the compiler generates, \
                so a marker cannot widen it."
    );

    /// E0004 — visibility violation on a method call: the rung on the
    /// declaration does not reach the site.
    ///
    /// Worded like its field sibling, and for the same reason: a reader who
    /// is refused needs to know what to write, and the ladder is short enough
    /// to say so exactly rather than in general.
    pub fn method_not_visible(
        method: &str,
        owner: &str,
        visibility: Visibility,
        span: Span,
    ) -> Self {
        let admits = match visibility {
            Visibility::Private => format!("only `{owner}` itself reaches it"),
            Visibility::Derived => {
                format!("only `{owner}` and the types deriving from it reach it")
            }
            Visibility::File => format!("only the file declaring `{owner}` reaches it"),
            Visibility::Crate => format!("only the crate declaring `{owner}` reaches it"),
            // Nothing is refused at the top rung; the arm keeps the match
            // exhaustive so a new rung cannot arrive unworded.
            Visibility::Public => String::from("it is visible everywhere"),
        };
        let wider = match visibility {
            Visibility::Private => "`pub(derived)`, `pub(file)`, `pub(crate)` or `pub`",
            Visibility::Derived | Visibility::File => "`pub(crate)` or `pub`",
            Visibility::Crate | Visibility::Public => "`pub`",
        };
        Self::new(
            ErrorCode::E0004,
            format!("Cannot call `{method}` on `{owner}`: it is {visibility}, so {admits}."),
            span,
        )
        .with_primary_label("method called here")
        .with_hint(format!("Mark it {wider} on its declaration to widen it."))
    }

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
        .with_hint("`self` names the receiver of a method. Move this code into a class method.")
    }

    /// `self` in the body of a class function that declared no receiver.
    ///
    /// A method only has a receiver when it declares one — `fn area(self)`.
    /// Written `fn area()`, it is an associated function called through the
    /// class, with no object to bind `self` to.
    pub fn self_in_receiverless_method(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "`self` is used in a method that takes no receiver",
            span,
        )
        .with_primary_label("`self` used here")
        .with_hint("Add the receiver to the signature: `fn name(self, ...)`.")
    }

    def_error!(
        is_op_non_user_type(found: &str) = E0001,
        "`is` and `!is` can only test against a class or struct type, but this is `{found}`",
        label = "not a class or struct",
        hint = "Name a class or struct after `is`, such as `value is Point`."
    );

    // E0006 — user-facing call-site arity mismatch.
    def_error!(
        wrong_argument_count(expected: usize, found: usize) = E0006,
        "Wrong number of arguments: expected {expected}, but the call passes {found}",
        label = "called with {found} argument(s)",
        hint = "Pass exactly {expected} argument(s), or change the parameter list of the function."
    );

    def_error!(
        print_unrenderable_type(ty: &str) = E0775,
        "`print` cannot render a value of type `{ty}`",
        label = "value printed here",
        hint = "A value-type `struct` / `enum`, a fixed-size array, a tuple \
                and a function all have no text form. Print the fields \
                (`p.x`), or print the result of a `toString()` method you define."
    );

    def_error!(
        argument_name_mismatch(position: usize, written: &str, declared: &str) = E0745,
        "Argument {position} is named `{written}`, but parameter {position} is `{declared}`",
        label = "named here",
        hint = "An argument name labels the parameter it is written in front \
                of; it does not move the value to a different one. Reorder the \
                arguments so each sits at its parameter's position, or drop \
                the name."
    );

    def_error!(
        argument_name_unknown(written: &str, callee: &str) = E0745,
        "`{callee}` has no parameter named `{written}`",
        label = "no parameter has this name",
        hint = "Check the name against the declaration; a label that matches \
                nothing is the mistake the name was written to catch."
    );

    def_error!(
        argument_name_not_accepted(written: &str) = E0745,
        "This call form does not take argument names, but `{written}:` names one",
        label = "argument name written here",
        hint = "Remove `{written}:` and pass the value by its position in the call."
    );
}
