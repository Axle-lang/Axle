//! Messages for a construct spelled the way another language writes it
//! (`else if` as `elif`, `function`, `for x in`, word operators, macro calls):
//! the parser names the Axle spelling instead of reporting a bare token.

// === Constructs of another language ===========================================
//
// Each of these is a spelling an author brings from elsewhere. The generic
// parse error would name the token *after* it (`expected `}`, found `.``), which
// sends the author looking for a missing brace; these name the word that is
// wrong and the form to write.

/// The language has no unconditional-loop statement; `while (true)` is it.
pub const ERR_LOOP_IS_NOT_A_STATEMENT: &str = "`loop` is not a statement in this language";
pub const HINT_LOOP_IS_NOT_A_STATEMENT: &str =
    "write `while (true) { … }` and leave it with `break`";

/// There is no `switch`; a value is branched on with `match`.
pub const ERR_SWITCH_IS_NOT_A_STATEMENT: &str = "`switch` is not a statement in this language";
pub const HINT_SWITCH_IS_NOT_A_STATEMENT: &str =
    "branch on a value with `match value { pattern => result, }`";

/// The iteration statement is `for`, with `of`.
pub const ERR_FOREACH_IS_NOT_A_STATEMENT: &str = "`foreach` is not a statement in this language";
pub const HINT_FOREACH_IS_NOT_A_STATEMENT: &str = "write `for (item of items) { … }`";

/// `else if` is two words.
pub fn else_if_spelling(word: &str) -> String {
    format!("`{word}` is not a keyword in this language")
}
pub const HINT_ELSE_IF_SPELLING: &str = "chain a condition with `else if (condition) { … }`";

/// A static of a primitive type written with `.`: the type's statics are
/// reached with `::`.
pub fn type_statics_spelling(type_name: &str, member: &str) -> String {
    format!("`{type_name}.{member}` reaches a static of the type `{type_name}` with `.`")
}

/// The spelling that replaces [`type_statics_spelling`]'s `.`.
pub fn hint_type_statics_spelling(type_name: &str, member: &str) -> String {
    format!("write `{type_name}::{member}`; `.` is for the members of a value")
}

/// There is no negated `if`.
pub const ERR_UNLESS_IS_NOT_A_STATEMENT: &str = "`unless` is not a statement in this language";
pub const HINT_UNLESS_IS_NOT_A_STATEMENT: &str = "write `if (!condition) { … }`";

/// A function is introduced by `fn`.
pub fn function_keyword_spelling(word: &str) -> String {
    format!("`{word}` does not declare a function in this language")
}
pub const HINT_FUNCTION_KEYWORD_SPELLING: &str =
    "declare it with `fn name(parameters) : ReturnType { … }`";

/// A `for` head names its iterable after `of`.
pub fn for_head_separator(separator: &str) -> String {
    format!("a `for` loop iterates with `of`, not `{separator}`")
}
pub const HINT_FOR_HEAD_SEPARATOR: &str = "write `for (item of items) { … }`";

/// A return type follows `:`.
pub const ERR_RETURN_TYPE_ARROW: &str = "a return type is written after `:`, not `->`";
pub const ERR_RETURN_TYPE_WITHOUT_COLON: &str = "the return type needs a `:` before it";
pub const HINT_RETURN_TYPE: &str = "write `fn name(parameters) : ReturnType { … }`";

/// `&&`, `||` and `!` are the logical operators.
pub fn word_operator(word: &str, symbol: &str) -> String {
    format!("`{word}` is not an operator in this language — write `{symbol}`")
}
pub const HINT_WORD_OPERATOR: &str = "the logical operators are `&&`, `||` and `!`";

/// There are no macros: `name!(…)` is a call without the `!`.
pub fn macro_call(name: &str) -> String {
    format!("`{name}!(…)` is not a macro call: this language has no macros")
}
pub fn macro_call_hint(name: &str) -> String {
    format!("call the function without the `!`: `{name}(…)`")
}

/// A `}` at file scope: it closes a block that is not open.
pub const ERR_UNMATCHED_CLOSING_BRACE: &str = "this `}` closes a block that is not open";
pub const HINT_UNMATCHED_CLOSING_BRACE: &str =
    "an earlier `}` already closed it, or a `{` is missing above — count the braces of the item before this one";

/// `new unzeroed T` without the `[count]` that makes it an array.
pub const ERR_UNZEROED_NEEDS_AN_ARRAY: &str = "`unzeroed` applies to an array allocation";
pub const HINT_UNZEROED_NEEDS_AN_ARRAY: &str =
    "write `unsafe { new unzeroed T[count] }`: an object is always constructed";
