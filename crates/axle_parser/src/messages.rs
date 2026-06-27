//! Error messages catalog for parser — one place to rename or
//! localise every user-facing string. Every constant is referenced
//! somewhere in the parser; dead entries should be pruned rather
//! than retained.

// === For-loop messages ===
pub const ERR_FOR_PATTERN_EXPECTED_CLOSE: &str = "Expected identifier in destructuring pattern";
pub const ERR_TRY_MUST_HAVE_CATCH: &str = "try statement must have at least one catch block";

// === Field/struct messages ===
pub const ERR_EXPECTED_FUNCTION_IN_CLASS: &str = "Expected function in class method";
pub const ERR_FIELD_INITIALIZERS_NOT_SUPPORTED: &str =
    "Field initializers are not yet supported. Use constructor instead.";

// === Declaration messages ===
pub const ERR_EXPECTED_TYPE_AFTER_ASYNC: &str = "Expected type after 'async'";
pub const ERR_WHERE_CLAUSES_UNIMPLEMENTED: &str =
    "'where' clauses are not yet supported (phase 05)";
pub const HINT_WHERE_CLAUSES: &str = "remove the 'where' clause";
pub const ERR_ABSTRACT_NATIVE_CONFLICT: &str =
    "a method cannot be both 'abstract' and 'native' — 'abstract' has no body to override, \
     'native' is backed by an FFI shim";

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
pub const ERR_ASYNC_ON_INTERFACE: &str = "async cannot be applied to interface";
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

// === Additional pattern and statement messages ===
pub const ERR_EXPECTED_PATTERN: &str = "Expected pattern";
pub const ERR_EXPECTED_MATCH_ARM_SEPARATOR: &str = "Expected ',' or ';' between match arms";
pub const ERR_EXPECTED_FOR_PATTERN: &str =
    "Expected identifier or destructuring pattern in for loop";
