//! Member-access / call-site diagnostics — method / field lookup,
//! visibility, namespace resolution, callability, `self` placement,
//! `is` operator domain.

use axle_ast::{Span, Visibility};

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

impl SemanticError {
    def_error!(
        method_not_found(type_name: &str, method: &str) = E0015,
        "Method `{method}` not found on type `{type_name}`"
    );

    def_error!(
        field_not_found(type_name: &str, field: &str) = E0016,
        "Field `{field}` not found on type `{type_name}`"
    );

    def_error!(
        field_on_nullable_receiver(field: &str, ty: &str) = E0001,
        "cannot access field `{field}` on possibly-null receiver of \
         type `{ty}` — the binding is not proven non-null in this scope",
        hint = "Use the safe-navigation operator `?.field` to short-\
                circuit on null, narrow first with `if (x != null) \
                {{ x.{field} }}`, or coalesce a fallback with \
                `(x ?? fallback).{field}`."
    );

    def_error!(
        index_on_nullable_receiver(ty: &str) = E0001,
        "cannot index a possibly-null receiver of type `{ty}` — the binding is \
         not proven non-null in this scope",
        hint = "Narrow first with `if (x != null) {{ x[i] }}`, or coalesce a \
                fallback with `(x ?? fallback)[i]`."
    );

    def_error!(
        method_on_nullable_receiver(method: &str, ty: &str) = E0001,
        "cannot call method `{method}` on possibly-null receiver of \
         type `{ty}` — the binding is not proven non-null in this scope",
        hint = "Use the safe-navigation operator `?.{method}()` to short-\
                circuit on null, narrow first with `if (x != null) \
                {{ x.{method}() }}`, or coalesce a fallback with \
                `(x ?? fallback).{method}()`."
    );

    def_error!(
        undefined_namespace(ns: &str) = E0017,
        "Undefined namespace or type: `{ns}`"
    );

    def_error!(
        ambiguous_stdlib_enum(name: &str) = E0017,
        "ambiguous enum `{name}` — more than one stdlib module declares an \
         enum with this name, so a bare `{name}::…` reference cannot pick one",
        hint = "This is a stdlib-internal name collision; report it. Enum \
                names are expected to be unique across stdlib modules."
    );

    def_error!(
        qualified_path_unsupported(path: &str) = E0017,
        "module-qualified paths are not supported here: `{path}`",
        hint = "Reference the enum or type by its own name (`Color::Red`), \
                not through a module qualifier (`module::Color::Red`) — \
                stdlib and sibling-module names resolve without the module \
                prefix."
    );

    def_error!(
        tuple_access_on_non_tuple(found: &str) = E0001,
        "`.N` element access requires a tuple value, but the receiver \
         has type `{found}`"
    );

    def_error!(
        tuple_index_out_of_bounds(index: u32, arity: usize) = E0016,
        "tuple element index `{index}` is out of bounds — the tuple \
         has {arity} element(s)"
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
        Self::with_hint(
            ErrorCode::E0004,
            format!(
                "Cannot access field `{field}` of `{owner}` - it is {visibility}, so {admits}."
            ),
            span,
            format!("Mark it {wider} on its declaration to widen it."),
        )
    }

    def_error!(
        visibility_on_internal_method(method: &str) = E0004,
        "`{method}` cannot carry a visibility marker — a `__` prefix names \
         the reserved internal namespace, and a widening marker says the \
         opposite of the name",
        hint = "Drop the `__` prefix to publish the method, or drop the \
                marker to keep it internal. `__` is reserved for three other \
                jobs besides privacy (collision refusal, builtin dispatch \
                key, ABI symbol name), so a name in it is not a rung to widen."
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
        Self::with_hint(
            ErrorCode::E0004,
            format!("Cannot call `{method}` on `{owner}` - it is {visibility}, so {admits}."),
            span,
            format!("Mark it {wider} on its declaration to widen it."),
        )
    }

    /// Callee expression is not callable (not a function, method,
    /// or builtin).
    pub fn callee_not_callable(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0018,
            "expression is not callable — only functions, methods, and builtins can be called",
            span,
            "Did you mean to call a function? Make sure the callee is a function identifier.",
        )
    }

    /// `self` outside a class method body.
    pub fn self_outside_class(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            "`self` used outside of a class method",
            span,
            "`self` names the receiver of a method. Move this code into a class method.",
        )
    }

    /// `self` in the body of a class function that declared no receiver.
    ///
    /// A method only has a receiver when it declares one — `fn area(self)`.
    /// Written `fn area()`, it is an associated function called through the
    /// class, with no object to bind `self` to.
    pub fn self_in_receiverless_method(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            "`self` used in a method that declares no receiver",
            span,
            "Add the receiver to the signature: `fn name(self, ...)`.",
        )
    }

    def_error!(
        is_op_non_user_type(found: &str) = E0001,
        "`is` / `!is` can only test against a class or struct type, got {found}"
    );

    // E0006 — user-facing call-site arity mismatch.
    def_error!(
        wrong_argument_count(expected: usize, found: usize) = E0006,
        "Wrong number of arguments: expected {expected}, found {found}"
    );

    def_error!(
        print_unrenderable_type(ty: &str) = E0775,
        "`print` cannot render a value of type `{ty}`",
        hint = "A value-type `struct` / `enum`, a fixed-size array, a tuple \
                and a function all have no text form. Print the fields \
                (`p.x`), or print the result of a `toString()` method you define."
    );

    def_error!(
        shared_wrap_arity(found: usize) = E0006,
        "`Shared::wrap` takes exactly one `own T` argument, found {found}"
    );

    def_error!(
        argument_name_mismatch(position: usize, written: &str, declared: &str) = E0745,
        "argument {position} is named `{written}`, but parameter {position} is \
         `{declared}`",
        hint = "An argument name labels the parameter it is written in front \
                of; it does not move the value to a different one. Reorder the \
                arguments so each sits at its parameter's position, or drop \
                the name."
    );

    def_error!(
        argument_name_unknown(written: &str, callee: &str) = E0745,
        "`{callee}` has no parameter named `{written}`",
        hint = "Check the name against the declaration; a label that matches \
                nothing is the mistake the name was written to catch."
    );

    def_error!(
        argument_name_not_accepted(written: &str) = E0745,
        "`{written}:` — this call form does not take argument names",
        hint = "A name is checked against the callee's declared parameters, \
                and they are not reachable here. Pass the value positionally."
    );

    def_error!(
        shared_try_unwrap_arity(found: usize) = E0006,
        "`Shared::try_unwrap` takes exactly one `Shared<T>` argument, found {found}"
    );

    def_error!(
        shared_downgrade_arity(found: usize) = E0006,
        "`Shared::downgrade` takes exactly one `Shared<T>` argument, found {found}"
    );

    def_error!(
        weak_upgrade_arity(found: usize) = E0006,
        "`Weak::upgrade` takes exactly one `Weak<T>` argument, found {found}"
    );
}
