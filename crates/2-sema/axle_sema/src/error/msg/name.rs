//! Name-resolution & declaration diagnostics — undefined / duplicate
//! / shadowing / reserved-prefix / immutability.

use crate::error::diag::def_error;
use crate::error::{ErrorCode, NameKind, SemanticError, SemanticErrorData};
use axle_ast::Span;

impl SemanticError {
    /// E0002 — identifier used in value position resolves to no binding.
    /// Carries [`SemanticErrorData::UndefinedName`] so the LSP can offer
    /// a typo-replacement quick fix off the typed name.
    pub fn undefined_variable(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0002,
            format!("Undefined variable: {name}"),
            span,
        )
        .with_data(SemanticErrorData::UndefinedName {
            name: name.to_string(),
            kind: NameKind::Variable,
        })
    }

    /// E0002 — call target resolves to no top-level function.
    pub fn undefined_function(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0002,
            format!("Undefined function: {name}"),
            span,
        )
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
        Self::with_hint(
            ErrorCode::E0002,
            format!(
                "`{method}` is a method of `{class}` — it cannot be imported and \
                 called as a bare function"
            ),
            span,
            format!("call it as `{class}::{method}(...)`"),
        )
        .with_data(SemanticErrorData::UndefinedName {
            name: method.to_string(),
            kind: NameKind::Function,
        })
    }

    /// E0036 — a cross-crate reference names an item the dependency does
    /// not declare.
    pub fn crate_item_not_found(dep: &str, item: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0036,
            format!("crate `{dep}` has no item named `{item}`"),
            span,
            format!("check the spelling, or that `{item}` is declared in `{dep}`"),
        )
    }

    /// E0756 — `use <path>::<name>;` where no module under `<path>` exports
    /// `<name>`, but some other module does. The written path is wrong, not
    /// the name, so the hint says where the symbol actually lives rather
    /// than asking the author to check a spelling that is already right.
    pub fn import_not_under_path(name: &str, written: &str, home: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0756,
            format!("`{written}` exports no `{name}`"),
            span,
            format!("`{name}` lives in `{home}` — import it from there"),
        )
    }

    /// E0756 — `use <path>::<name>;` where `<name>` is exported by no module
    /// at all. A different message from [`Self::import_not_under_path`] on
    /// purpose: nothing can be suggested, because this is a misspelling
    /// rather than a misplaced path.
    pub fn import_names_nothing(name: &str, written: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0756,
            format!("no module exports `{name}`"),
            span,
            format!(
                "check the spelling — nothing under `{written}`, or anywhere else, declares it"
            ),
        )
    }

    /// E0028 — a cross-crate reference names an item that exists in the
    /// dependency but is not `pub`.
    pub fn crate_item_not_public(dep: &str, item: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0028,
            format!("`{item}` is private to crate `{dep}`"),
            span,
            format!("mark `{item}` as `pub` in crate `{dep}` to export it"),
        )
    }

    /// E0035 — a `use dep::<name>` imports a dependency crate's `pub` top-level
    /// global (a `const` / type-first variable). The cross-crate export table
    /// carries only functions and types, so a public global has no export
    /// representation. Raised at the **import site** (the actual cross-crate
    /// reference), so an intra-crate `pub const` — used only within its own
    /// crate — is never flagged; only a real cross-crate import reads this,
    /// with the clear limitation instead of the misleading E0036 ("no such
    /// item").
    pub fn cross_crate_pub_global_unsupported(name: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0035,
            format!("public global `{name}` cannot be exported across crates"),
            span,
            format!(
                "a public global is not a cross-crate item — expose `{name}` \
                 through a `pub fn` accessor, or keep it private to this crate"
            ),
        )
    }

    def_error!(duplicate_declaration(name: &str) = E0003, "Duplicate declaration: {name}");
    def_error!(
        duplicate_variable_in_scope(name: &str) = E0003,
        "Duplicate variable '{name}' in the same scope"
    );
    def_error!(duplicate_parameter(name: &str) = E0003, "Duplicate parameter name '{name}'");
    def_error!(
        duplicate_enum_variant(enum_name: &str, variant: &str) = E0003,
        "Duplicate variant `{variant}` in enum `{enum_name}`"
    );
    def_error!(
        immutable_assignment(name: &str) = E0004,
        "Cannot assign to immutable variable '{name}'"
    );
    def_error!(
        readonly_field_write(field: &str, class: &str) = E0004,
        "Cannot assign to readonly field '{field}' of '{class}' outside its constructor"
    );

    /// E0003 — a top-level user `fn` tried to shadow a prelude name.
    pub fn prelude_name_reserved(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0003,
            format!(
                "`{name}` is a reserved prelude function name and \
                 cannot be redeclared at the top level. \
                 Define a method on a class instead if you need a custom `{name}`."
            ),
            span,
        )
    }

    /// E0002 — a user identifier starts with the compiler-reserved
    /// `__` prefix. Allowed inside stdlib sources only.
    pub fn reserved_internal_identifier(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0002,
            format!(
                "Identifier `{name}` is reserved for the compiler and \
                 standard library — names starting with `__` cannot \
                 be used in user code."
            ),
            span,
        )
    }

    /// E0002 — a stdlib library type was referenced without an explicit `use`.
    pub fn stdlib_type_needs_use(name: &str, module_path: &str, span: Span) -> Self {
        let use_path = module_path.replace('/', "::");
        Self::with_hint(
            ErrorCode::E0002,
            format!("`{name}` is not in scope"),
            span,
            format!("Add `use {use_path}::{name};` at the top of the file."),
        )
        .with_data(SemanticErrorData::StdlibTypeNeedsUse {
            name: name.to_string(),
            module_path: module_path.to_string(),
        })
    }

    /// E0001 — a `@link_name(...)` annotation is present but malformed
    /// (no argument, a named argument, a non-string argument, or an
    /// empty string). Silently falling back to the standard mangling
    /// would either leave an undefined symbol at link time or bind the
    /// wrong one, so the rejected annotation is named.
    pub fn malformed_link_name(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            "malformed `@link_name` annotation",
            span,
            "Pass a single non-empty string literal: `@link_name(\"symbol\")`.",
        )
    }

    /// E0001 — an `@upsert(...)` annotation is present but names no role this
    /// language has. The author asked for the lookup-then-update fusion; taking
    /// the annotation as absent would leave them reading unchanged output with
    /// nothing to explain it.
    pub fn malformed_upsert_role(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            "malformed `@upsert` annotation",
            span,
            "Pass one of the five roles as a string literal: `@upsert(\"lookup\")`,              `\"insert\"`, `\"probe\"`, `\"slot_read\"` or `\"slot_write\"`.",
        )
    }

    /// A function carries both `@fast` and `@strict`, which request
    /// opposite floating-point contraction modes.
    pub fn conflicting_fp_mode(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            "conflicting `@fast` and `@strict` floating-point annotations",
            span,
            "Keep only one: `@fast` relaxes IEEE-754 for speed, `@strict` pins it.",
        )
    }

    /// LHS of `=` isn't one of the five allowed lvalue shapes.
    pub fn invalid_assignment_target(span: Span) -> Self {
        Self::new(ErrorCode::E0001, "invalid assignment target", span)
    }

    /// Field write whose receiver is a by-value temporary
    /// (struct literal, call result, …) — codegen would spill the
    /// value into a fresh alloca and discard the write at end of
    /// function. Rejected so the user routes through a borrow.
    pub fn cannot_mutate_temporary_field(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            "cannot mutate a field of a temporary value",
            span,
            "Bind the value to a local first, or take a borrow (`&` / heap allocation) before writing.",
        )
    }
}
