//! Error messages catalog for parser — one place to rename or
//! localise every user-facing string. Every constant is referenced
//! somewhere in the parser; dead entries should be pruned rather
//! than retained. Messages that interpolate a token render it through
//! its `Display` (the source spelling) — never `{:?}` Debug, which would
//! leak the internal variant name to the user.

use axle_lexer::Token;

/// "expected a declaration, found <token>" — the top-level fallback when
/// the next token starts neither a declaration nor a recognizable
/// statement. Centralised so the wording lives in one place and the token
/// is rendered via `Display`, not Debug.
pub fn expected_declaration(found: &Token) -> String {
    format!(
        "expected a declaration (fn, class, struct, trait, enum, type, const, use), found {found}"
    )
}

/// "<expected-pattern>, found <token>" — the match/destructuring fallback.
pub fn expected_pattern(found: &Token) -> String {
    format!("{ERR_EXPECTED_PATTERN}, found {found}")
}

/// "expected `<wanted>`, found `<found>`" — a specific-token expectation.
pub fn expected_token(wanted: &Token, found: &Token) -> String {
    format!("expected {wanted}, found {found}")
}

/// "expected an identifier, found `<token>`".
pub fn expected_identifier(found: &Token) -> String {
    format!("expected an identifier, found {found}")
}

/// "expected the identifier `<wanted>`, found `<found>`".
pub fn expected_named_identifier(wanted: &str, found: &Token) -> String {
    format!("expected the identifier `{wanted}`, found {found}")
}

/// "`<token>` is not a binary operator".
pub fn not_a_binary_operator(found: &Token) -> String {
    format!("{found} is not a binary operator")
}

/// "unexpected `<token>` in expression position".
pub fn unexpected_in_expression(found: &Token) -> String {
    format!("unexpected {found} in expression position")
}

/// "expected an identifier or `{{` after `::` in a use path, found `<token>`".
pub fn expected_use_path_segment(found: &Token) -> String {
    format!("expected an identifier or `{{` after `::` in a use path, found {found}")
}

// === For-loop messages ===
pub const ERR_FOR_PATTERN_EXPECTED_CLOSE: &str = "Expected identifier in destructuring pattern";
pub const ERR_TRY_MUST_HAVE_CATCH: &str = "try statement must have at least one catch block";
pub const PARSE_NESTING_TOO_DEEP: &str =
    "expression or type nesting is too deep — simplify the deeply-nested construct";

// === Field/struct messages ===
pub const ERR_EXPECTED_FUNCTION_IN_CLASS: &str = "Expected function in class method";
pub const ERR_FIELD_INITIALIZERS_NOT_SUPPORTED: &str =
    "Field initializers are not yet supported. Use constructor instead.";

// === Declaration messages ===
pub const ERR_EXPECTED_TYPE_AFTER_ASYNC: &str = "Expected type after 'async'";
// A recognizable statement (a call, `if`, `for`, an assignment, …) sitting
// at file scope. The tokens are well-formed — only the placement is wrong —
// so this earns an actionable diagnostic instead of the cryptic
// "expected declaration, got …".
pub const ERR_STATEMENT_AT_TOP_LEVEL: &str =
    "statements can only appear inside a function body, not at the top level";
pub const HINT_STATEMENT_AT_TOP_LEVEL: &str =
    "move it into a function, e.g. `fn main() : void { … }`";
pub const ERR_WHERE_CLAUSES_UNIMPLEMENTED: &str =
    "'where' clauses are not yet supported (phase 05)";
pub const HINT_WHERE_CLAUSES: &str = "remove the 'where' clause";

// === `async` on a declaration that doesn't accept it ===
// One full pre-formatted message per declaration kind. Routed
// through `parse_declaration`'s `deny_async(is_async, message)`
// helper. Concatenating the kind label with the template ("async
// cannot be applied to …") at each call site would duplicate the
// label across nine sites; one pre-formatted message per kind avoids
// drift in the diagnostic phrasing when a new declaration kind
// joins the dispatch.
pub const ERR_ASYNC_ON_VARIABLE_DECL: &str = "async cannot be applied to variable declaration";
pub const ERR_ASYNC_ON_CLASS: &str = "async cannot be applied to class";
pub const ERR_ASYNC_ON_STRUCT: &str = "async cannot be applied to struct";
pub const ERR_ASYNC_ON_TRAIT: &str = "async cannot be applied to trait";
pub const ERR_ASYNC_ON_ENUM: &str = "async cannot be applied to enum";
pub const ERR_ASYNC_ON_TYPE_ALIAS: &str = "async cannot be applied to type alias";
pub const ERR_ASYNC_ON_USE: &str = "async cannot be applied to use";
pub const ERR_ASYNC_ON_EXCEPTION: &str = "async cannot be applied to exception";

// === `pub` on a declaration that cannot be exported ===
// `use` brings names in — it defines no exportable item, so a leading
// `pub` is meaningless on it.
pub const ERR_PUB_ON_USE: &str = "'pub' cannot be applied to a use declaration";

// === Expression messages ===
pub const ERR_EXPECTED_LBRACE_AFTER_ASYNC: &str = "Expected '{' after 'async' in expression";
pub const ERR_UNEXPECTED_POSTFIX: &str = "Unexpected postfix operator";
// A postfix `!` on an expression is the reserved surface for capturing a
// fallible expression's outcome into a `Result`-like value. That carrier
// and its lowering are not built, so a trailing `!` is rejected with a
// signposted message instead of the generic "expected `;`" a bare `!`
// would otherwise produce.
pub const ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED: &str =
    "capturing a fallible expression's outcome with a postfix `!` is not supported";
pub const HINT_POSTFIX_BANG_CAPTURE: &str =
    "handle the failure directly: propagate with `?`, recover with an inline \
     `catch`, or use a `try` statement";
pub const ERR_TUPLE_INDEX_TOO_LARGE: &str =
    "tuple element index is too large — must fit in a 32-bit unsigned integer";
pub const ERR_TUPLE_CHAINED_ACCESS_AMBIGUOUS: &str =
    "chained tuple access like `x.0.1` is lexed as `x` `.` `0.1` (a float literal) — \
     parenthesise the inner access: `(x.0).1`";
pub const ERR_EXPECTED_LAMBDA_PARAM_NAME: &str = "Expected parameter name in lambda";
pub const ERR_NOT_A_LAMBDA: &str = "Not a lambda expression";

// === Statement terminator ===
// The language has no automatic semicolon insertion: every statement
// ends with `;`. A missing terminator is recorded as a local error and
// recovered from (the rest of the block keeps parsing) rather than
// aborting the whole block.
pub const ERR_EXPECTED_SEMICOLON: &str = "expected `;` to end the statement";
pub const HINT_EXPECTED_SEMICOLON: &str = "add a `;` after the statement";

// === `@derive(...)` desugaring ===
// One message per derivable trait's hand-written-collision case, plus the
// generic-class refusal. The "unknown trait" message is built dynamically
// from the registry in `derive::Parser::unknown_trait_msg` (it lists the
// available set), so it has no constant here.
pub const ERR_DERIVE_ON_GENERIC_CLASS: &str = "@derive is not supported on a generic class yet";
pub const ERR_DERIVE_EQ_COLLISION: &str = "cannot derive `Eq`: `equals` is already defined";
pub const ERR_DERIVE_ORD_COLLISION: &str = "cannot derive `Ord`: `compareTo` is already defined";
pub const ERR_DERIVE_HASHABLE_COLLISION: &str =
    "cannot derive `Hashable`: `hashCode` is already defined";
pub const ERR_DERIVE_TOSTRING_COLLISION: &str =
    "cannot derive `ToString`: `toString` is already defined";
pub const ERR_DERIVE_CLONE_COLLISION: &str = "cannot derive `Clone`: `clone` is already defined";

// === `@derive(...)` argument shape ===
// A `@derive` argument must name a trait (`@derive(Eq)`); a string
// literal (`@derive("Eq")`) or a number (`@derive(1)`) is not a name.
pub const ERR_DERIVE_ARG_NOT_TRAIT: &str = "a `@derive` argument must be a trait name";

// === `dyn` trait-object marker ===
// `dyn` is an optional clarity prefix on a trait name. It cannot be
// repeated, and it applies only to a trait — never to a primitive, a
// SIMD vector, an array, or a tuple.
pub const ERR_DYN_REPEATED: &str = "`dyn` cannot be repeated — write `dyn Trait` once";
pub const ERR_DYN_ON_PRIMITIVE: &str =
    "`dyn` applies only to a trait name, not a primitive or other built-in type";

// === Trait / `impl Self` table + `match type` arm ===
pub const ERR_EXPECTED_SELF_AFTER_IMPL: &str = "expected `Self` after `impl` in a trait table";
pub const ERR_EXPECTED_SELF_IN_WHERE_GUARD: &str = "expected `Self` in a `_ where Self: …` guard";
// Shared by the trait `impl Self` table and a `match type` arm — both
// spell the compile-time failure branch `unsupported "msg"`.
pub const ERR_EXPECTED_MESSAGE_AFTER_UNSUPPORTED: &str =
    "expected a message string after `unsupported`";
// `=>` (canonical) or `->` (accepted alternative) introduces the body of a
// `match` / `match type` / trait-table / lambda arm.
pub const ERR_EXPECTED_ARM_ARROW: &str = "expected `=>` before the arm body";

// === `when` conditional-method block ===
pub const ERR_EXPECTED_METHOD_IN_WHEN: &str = "expected a method inside a `when` block";

// === Additional pattern and statement messages ===
pub const ERR_EXPECTED_PATTERN: &str = "Expected pattern";
pub const ERR_EXPECTED_MATCH_ARM_SEPARATOR: &str = "Expected ',' or ';' between match arms";
pub const ERR_EXPECTED_FOR_PATTERN: &str =
    "Expected identifier or destructuring pattern in for loop";
