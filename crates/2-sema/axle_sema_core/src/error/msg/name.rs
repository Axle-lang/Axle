//! Name-resolution & declaration diagnostics — undefined / duplicate
//! / shadowing / reserved-prefix / immutability.

use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, NameKind, SemanticError, SemanticErrorData};

impl SemanticError {
    /// E0002 — identifier used in value position resolves to no binding.
    /// Carries [`SemanticErrorData::UndefinedName`] so the LSP can offer
    /// a typo-replacement quick fix off the typed name.
    pub fn undefined_variable(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0002,
            format!("Undefined variable: `{name}`"),
            span,
        )
        .with_primary_label("no variable of this name in scope")
        .with_hint(format!(
            "Check the spelling of `{name}`, or declare it with `let` or `var` before this line."
        ))
        .with_data(SemanticErrorData::UndefinedName {
            name: name.to_string(),
            kind: NameKind::Variable,
        })
    }

    /// E0002 — call target resolves to no top-level function.
    pub fn undefined_function(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0002,
            format!("Undefined function: `{name}`"),
            span,
        )
        .with_primary_label("no function of this name in scope")
        .with_hint(format!(
            "Check the spelling of `{name}`, or declare `fn {name}(…)` at the top level."
        ))
        .with_data(SemanticErrorData::UndefinedName {
            name: name.to_string(),
            kind: NameKind::Function,
        })
    }

    /// E0002 — `use …::method;` brought in a name that exists only as a
    /// class method, so it cannot be called as a bare free function. Names
    /// the owning class (discovered from stdlib metadata) so the fix is a
    /// `Class::method(...)` qualified call.
    pub fn imported_name_is_method(method: &str, class: &str, span: Span) -> Self {
        Self::new(ErrorCode::E0002, format!(
                "`{method}` is a method of `{class}`, so a `use` cannot bring it in as a bare function"
            ), span)
            .with_primary_label("imported here as a free function")
            .with_hint(format!("Call it as `{class}::{method}(...)`."))
        .with_data(SemanticErrorData::UndefinedName {
            name: method.to_string(),
            kind: NameKind::Function,
        })
    }

    /// E0036 — a cross-crate reference names an item the dependency does
    /// not declare.
    pub fn crate_item_not_found(dep: &str, item: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0036,
            format!("Crate `{dep}` has no item named `{item}`"),
            span,
        )
        .with_primary_label("no such item in this crate")
        .with_hint(format!(
            "Check the spelling of `{item}`, or declare it in `{dep}`."
        ))
    }

    /// E0756 — `use <path>::<name>;` where no module under `<path>` exports
    /// `<name>`, but some other module does. The written path is wrong, not
    /// the name, so the hint says where the symbol actually lives rather
    /// than asking the author to check a spelling that is already right.
    pub fn import_not_under_path(name: &str, written: &str, home: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0756,
            format!("`{written}` does not export `{name}`"),
            span,
        )
        .with_primary_label("imported from the wrong module")
        .with_hint(format!("Import `{name}` from `{home}` instead."))
    }

    /// E0756 — `use <path>::<name>;` where `<name>` is exported by no module
    /// at all. A different message from [`Self::import_not_under_path`] on
    /// purpose: nothing can be suggested, because this is a misspelling
    /// rather than a misplaced path.
    pub fn import_names_nothing(name: &str, written: &str, span: Span) -> Self {
        Self::new(ErrorCode::E0756, format!("No module exports `{name}`"), span)
            .with_primary_label("not exported by any module")
            .with_hint(format!(
                "Check the spelling of `{name}`: nothing under `{written}`, or anywhere else, declares it."
            ))
    }

    /// E0028 — a cross-crate reference names an item that exists in the
    /// dependency but is not `pub`.
    pub fn crate_item_not_public(dep: &str, item: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0028,
            format!("`{item}` is private to crate `{dep}`"),
            span,
        )
        .with_primary_label("private item used here")
        .with_hint(format!(
            "Mark `{item}` `pub` in crate `{dep}` to export it."
        ))
    }

    def_error!(
        duplicate_declaration(name: &str) = E0003,
        "`{name}` is declared twice",
        label = "declared a second time here",
        hint = "Rename one of the two declarations of `{name}`, or remove the duplicate."
    );
    def_error!(
        inherited_field_changes_type(name: &str, base: &str, expected: &str, found: &str) = E0003,
        "`{base}` already declares `{name}`, as a `{expected}`, and this declares it as a \
         `{found}`",
        label = "declared again here with another type",
        hint = "Rename this field, or give it the type `{expected}`: the methods of `{base}` \
                read `{name}` as a `{expected}`."
    );
    def_error!(
        duplicate_variable_in_scope(name: &str) = E0003,
        "Duplicate variable `{name}` in the same scope",
        label = "declared a second time here",
        hint = "Rename one of the two variables, or write to the first one instead of declaring `{name}` again."
    );
    def_error!(
        duplicate_parameter(name: &str) = E0003,
        "Duplicate parameter name `{name}`",
        label = "second parameter with this name",
        hint = "Rename one of the two parameters called `{name}`."
    );
    def_error!(
        duplicate_enum_variant(enum_name: &str, variant: &str) = E0003,
        "Duplicate variant `{variant}` in enum `{enum_name}`",
        label = "second variant with this name",
        hint = "Rename one of the two `{variant}` variants of `{enum_name}`."
    );
    def_error!(
        immutable_assignment(name: &str) = E0004,
        "Cannot assign to immutable variable `{name}`",
        label = "assigned here, but declared with `let`",
        hint = "`{name}` is a `let`, which is never reassigned. Declare it `var {name}` if \
                the body gives it a new value."
    );
    def_error!(
        local_reuses_parameter_name(name: &str) = E0003,
        "`{name}` is a parameter of this function, and a local cannot take its name",
        label = "local declared with a parameter's name",
        hint = "Inside the body `{name}` keeps naming the value the caller passed. Name the \
                local for what it holds: `var left = {name};` for a copy the body changes \
                (`var left = copy {name};` for a struct it changes in part)."
    );
    def_error!(
        let_value_written(name: &str) = E0004,
        "`{name}` is a `let` holding a value, and this write changes it",
        label = "written here, to a `let`",
        hint = "A struct, a tuple or a `T[N]` held by a `let` keeps its whole value. Declare \
                it `var {name}` if the body changes it."
    );
    def_error!(
        parameter_reassignment(name: &str) = E0004,
        "Cannot reassign the parameter `{name}`",
        label = "assigned here",
        hint = "A parameter keeps the value the caller passed. Copy it into a local of its \
                own name the body reassigns: `var left = {name};` (`var left = copy {name};` \
                for a struct it changes in part)."
    );
    def_error!(
        readonly_field_write(field: &str, class: &str) = E0004,
        "Cannot assign to readonly field `{field}` of `{class}` outside its constructor",
        label = "written here, outside the constructor",
        hint = "Assign `{field}` only inside a constructor of `{class}`, or drop the \
                `readonly` marker from its declaration."
    );

    /// E0003 — a top-level user `fn` tried to shadow a prelude name.
    pub fn prelude_name_reserved(name: &str, span: Span) -> Self {
        Self::new(ErrorCode::E0003, format!("`{name}` is a reserved prelude function name and cannot be redeclared at the top level"), span)
            .with_primary_label("redeclared here")
            .with_hint(format!("Define a method on a class instead if you need a custom `{name}`."))
    }

    /// E0003 — a top-level user `fn` took the name of a compiler
    /// intrinsic (`getUnchecked` / `setUnchecked`). The call site is
    /// resolved by name before any user function is looked up, so a
    /// declaration under that name could never be reached — it is refused
    /// where it is written rather than shadowed where it is called.
    pub fn reserved_intrinsic_name(name: &str, span: Span) -> Self {
        Self::new(ErrorCode::E0003, format!("`{name}` is a compiler intrinsic and cannot be declared as a function"), span)
            .with_primary_label("declared as a function here")
            .with_hint(format!("A call to `{name}` always reaches the intrinsic, so this declaration could never run. Pick another name."))
    }

    /// E0002 — a user identifier starts with the compiler-reserved
    /// `__` prefix. Allowed inside stdlib sources only.
    pub fn reserved_internal_identifier(name: &str, span: Span) -> Self {
        Self::new(ErrorCode::E0002, format!("Identifier `{name}` is reserved for the compiler and standard library"), span)
            .with_primary_label("`__` name used here")
            .with_hint(format!("Names starting with `__` cannot be used in user code. Rename `{name}` without the `__` prefix."))
    }

    /// E0002 — a stdlib library type was referenced without an explicit `use`.
    /// The LSP reads the `` `name` is not in scope `` phrasing when `data` is
    /// absent, so this message keeps that shape.
    pub fn stdlib_type_needs_use(name: &str, module_path: &str, span: Span) -> Self {
        let use_path = module_path.replace('/', "::");
        Self::new(ErrorCode::E0002, format!("`{name}` is not in scope"), span)
            .with_primary_label("used here, but not imported")
            .with_hint(format!(
                "Add `use {use_path}::{name};` at the top of the file."
            ))
            .with_data(SemanticErrorData::StdlibTypeNeedsUse {
                name: name.to_string(),
                module_path: module_path.to_string(),
            })
    }

    /// E0001 — an `@upsert(...)` annotation is present but names no role this
    /// language has. The author asked for the lookup-then-update fusion; taking
    /// the annotation as absent would leave them reading unchanged output with
    /// nothing to explain it.
    pub fn malformed_upsert_role(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "`@upsert` is given a role that does not exist",
            span,
        )
        .with_primary_label("role not recognised here")
        .with_hint(
            "Pass one of the five roles as a string literal: `@upsert(\"lookup\")`, \
             `\"insert\"`, `\"probe\"`, `\"slot_read\"` or `\"slot_write\"`.",
        )
    }

    /// LHS of `=` isn't one of the five allowed lvalue shapes.
    pub fn invalid_assignment_target(span: Span) -> Self {
        Self::new(ErrorCode::E0001, "Cannot assign to this expression", span)
            .with_primary_label("not a place that can hold a value")
            .with_hint("Assign to a variable, a field such as `obj.field`, or an element such as `items[i]`.")
    }

    /// `*x = v` where `x` leads to an object or an array: a value of either is an
    /// address, so nothing can be written in the place of the whole.
    pub fn object_replaced_through_star(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "`*` cannot replace a whole object or array",
            span,
        )
        .with_primary_label("the object behind `*` cannot be overwritten")
        .with_hint(
            "Write its fields or its elements, or give the variable another object: `x = …`.",
        )
    }

    /// Field write whose receiver is a by-value temporary
    /// (struct literal, call result, …) — codegen would spill the
    /// value into a fresh alloca and discard the write at end of
    /// function. Rejected so the user routes through a variable.
    pub fn cannot_mutate_temporary_field(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "Cannot write a field of a temporary value",
            span,
        )
        .with_primary_label("temporary written here")
        .with_hint("Bind the value to a `var` first, then write the field of that variable.")
    }
}
