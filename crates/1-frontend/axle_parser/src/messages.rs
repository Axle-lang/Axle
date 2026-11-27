//! Error messages catalogue for parser — one place to rename or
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

/// `new shared C(..)`: the allocation modifier that `share new C(..)` replaced.
/// The fault is the word `shared`, which reads as a class name here, so the
/// generic "expected `(`" would point at the class that follows it.
pub const ERR_NEW_SHARED_RETIRED: &str =
    "`new shared` is not an allocation form: `shared` would be the class name here";

/// The replacement for [`ERR_NEW_SHARED_RETIRED`], naming the class the author wrote.
pub fn new_shared_retired_hint(class_name: &str) -> String {
    format!("`share` is a prefix verb: write `share new {class_name}(..)`")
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
pub const HINT_NESTING_TOO_DEEP: &str =
    "bind the inner part to a `let`, or move it into a function of its own";
pub const PARSE_STATEMENT_NESTING_TOO_DEEP: &str =
    "statements are nested too deeply — move the inner block into a function of its own";
pub const HINT_STATEMENT_NESTING_TOO_DEEP: &str =
    "a long `else if` ladder is a `match`; a block this deep is a function";
pub const PARSE_CHAIN_TOO_LONG: &str =
    "this chain of operators, calls or suffixes is too long to be read back reliably";
pub const HINT_CHAIN_TOO_LONG: &str = "split it over several `let` bindings";

// === Field/struct messages ===
pub const ERR_EXPECTED_FUNCTION_IN_CLASS: &str = "Expected function in class method";

// === Declaration messages ===
pub const ERR_EXPECTED_TYPE_AFTER_ASYNC: &str = "Expected type after 'async'";

/// An enum that declares its own `from`, the name of the conversion every
/// payload-free enum receives.
pub const ERR_ENUM_FROM_DECLARED: &str =
    "an enum receives `from(raw)` from the compiler, so it cannot declare its own";
pub const HINT_ENUM_FROM_DECLARED: &str =
    "`E::from(raw)` converts a representation back to the enum and \
    answers `null` for a value no variant has; give your method another name";

/// An enum's tag type written in its `:` list rather than after `as`.
pub const ERR_ENUM_BACKING_AFTER_COLON: &str =
    "an enum's representation is written after `as`, not in its `:` list";
pub const HINT_ENUM_BACKING_AFTER_COLON: &str = "`:` lists the traits an enum implements; its tag \
    type is written `enum Level as i8 : Area { … }`.";

// === Type and interpolation messages ===
pub const ERR_EXPECTED_TYPE: &str = "Expected type";
pub const ERR_ARRAY_SIZE_NEGATIVE: &str = "Array size must be non-negative";
pub const ERR_ARRAY_SIZE_NOT_LITERAL: &str =
    "Array size must be an integer literal, not a computed expression";
pub const ERR_UNTERMINATED_INTERPOLATION: &str = "Unterminated string interpolation";

/// "unexpected `<token>` after the expression in a `${…}` hole".
pub fn trailing_in_interpolation(found: &Token) -> String {
    format!("unexpected {found} after the expression in a `${{…}}` hole")
}

// === Annotation and use messages ===
pub const ERR_USE_EMPTY_GROUP: &str = "Empty `{}` group in use declaration";
pub const ERR_VECTORIZE_NOT_BEFORE_LOOP: &str =
    "`@vectorize` / `@unroll` must precede a `for`, `while`, or `do` loop";
pub const ERR_ANNOTATION_NAME_EXPECTED: &str =
    "expected an annotation name (e.g. `vectorize`) after `@`";
pub const ERR_VECTORIZE_UNKNOWN_ARGUMENT: &str =
    "unknown `@vectorize` argument; supported: `disable`, `width: N`";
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
// One pre-formatted message per kind, routed through `parse_declaration`'s
// `deny_async`; concatenating the template at each site would duplicate it
// and let the phrasing drift as new kinds join.
pub const ERR_ASYNC_ON_VARIABLE_DECL: &str = "async cannot be applied to variable declaration";
pub const ERR_ASYNC_ON_CLASS: &str = "async cannot be applied to class";
pub const ERR_ASYNC_ON_STRUCT: &str = "async cannot be applied to struct";
pub const ERR_ASYNC_ON_TRAIT: &str = "async cannot be applied to trait";
pub const ERR_ASYNC_ON_ENUM: &str = "async cannot be applied to enum";
pub const ERR_ASYNC_ON_IMPL: &str = "async cannot be applied to an impl block";
pub const ERR_ASYNC_ON_TYPE_ALIAS: &str = "async cannot be applied to type alias";
pub const ERR_ASYNC_ON_USE: &str = "async cannot be applied to use";
pub const ERR_ASYNC_ON_EXCEPTION: &str = "async cannot be applied to exception";
pub const ERR_ASYNC_ON_FIELD: &str = "async cannot be applied to field";

// === `static` where there is nothing for it to modify ===
// A struct has no class behind it and an enum variant is not storage, so
// the modifier is refused rather than consumed and dropped.
pub const ERR_STATIC_ON_STRUCT_FIELD: &str =
    "static cannot be applied to a struct field — it is class-level storage, \
     and a struct is a value with no class behind it";

pub const ERR_STATIC_ON_ENUM_VARIANT: &str =
    "static cannot be applied to an enum variant — a variant is not storage";

// === `extern "<abi>"` marker ===
// The ABI string is part of the marker: it decides the calling convention and the
// record layout, and a defaulted one would be a silent guess at the one boundary
// where a wrong guess is unrecoverable.
pub const ERR_EXTERN_ABI_MISSING: &str = "`extern` must name its ABI as a string literal";
pub const HINT_EXTERN_ABI: &str = "write `extern \"C\"` — the platform C ABI is the one supported";

/// The refusal for an ABI spelling no calling convention answers to.
/// Echoes the spelling back so the reader sees their own typo.
pub fn extern_abi_unknown(spelling: &str) -> String {
    format!("unknown ABI `\"{spelling}\"`")
}

// In type position the marker governs a function type and nothing else: a
// record's layout is declared where the record is, and a scalar has one
// representation on both sides. Naming that is cheaper than letting the
// tuple branch report a missing `=>` three tokens later.
pub const ERR_EXTERN_TYPE_NOT_A_FUNCTION: &str =
    "`extern \"<abi>\"` in type position must be followed by a function type";
pub const HINT_EXTERN_TYPE_NOT_A_FUNCTION: &str =
    "write the parameter list and the return type: `extern \"C\" (i32, ptr) => i64`";

/// The contextual word introducing an `extern` block's library. Not a
/// keyword: reserving it would cost every program that named something
/// `from`, and one lookahead is cheaper than that.
pub const EXTERN_FROM: &str = "from";
pub const ERR_EXTERN_BLOCK_LIB_MISSING: &str =
    "`extern ... from` must name its library as a string literal";
pub const HINT_EXTERN_BLOCK_LIB: &str =
    "write the library the symbols come from: `extern \"C\" from \"user32\" { … }`";

/// The word that is *not* a keyword, matched as an identifier ahead of a
/// declaration keyword so the refusal below can be phrased. A constant
/// because the parser matches it and the message names it.
pub const RETIRED_NATIVE_SPELLING: &str = "native";
/// `native fn` / `native struct` / `native class` reach the declaration
/// parsers as an identifier where a declaration was expected, so without
/// this the reader is told a statement cannot sit at the top level —
/// true about the token, silent about the cause.
pub const ERR_NATIVE_IS_NOT_A_KEYWORD: &str =
    "`native` is not a keyword — the C boundary is spelled `extern \"C\"`";

// === Expression messages ===
pub const ERR_EXPECTED_LBRACE_AFTER_ASYNC: &str = "Expected '{' after 'async' in expression";
pub const ERR_UNEXPECTED_POSTFIX: &str = "Unexpected postfix operator";
// A postfix `!` is the reserved surface for capturing a fallible expression's
// outcome into a `Result`-like value; that carrier is not built, so a trailing `!`
// gets a signposted message instead of the generic "expected `;`".
pub const ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED: &str =
    "capturing a fallible expression's outcome with a postfix `!` is not supported";
pub const HINT_POSTFIX_BANG_CAPTURE: &str =
    "handle the failure directly: recover with an inline `catch`, or use a \
     `try` statement";
pub const ERR_POSTFIX_QUESTION_UNSUPPORTED: &str =
    "`?` does not propagate a failure — it is the absence operator";
pub const HINT_POSTFIX_QUESTION: &str =
    "the failure is declared in the enclosing `!` error set, so the call needs \
     no marker; convert it with `catch` if the caller expects another type";
pub const ERR_TUPLE_INDEX_TOO_LARGE: &str =
    "tuple element index is too large — must fit in a 32-bit unsigned integer";
pub const ERR_TUPLE_CHAINED_ACCESS_AMBIGUOUS: &str =
    "chained tuple access like `x.0.1` is lexed as `x` `.` `0.1` (a float literal) — \
     parenthesise the inner access: `(x.0).1`";
pub const ERR_EXPECTED_LAMBDA_PARAM_NAME: &str = "Expected parameter name in lambda";
pub const ERR_NOT_A_LAMBDA: &str = "Not a lambda expression";

// === `synchronized` lock ===
// The lock expression is part of the statement's shape, not a decoration:
// a key-less block would share one implicit mutex with every other, so a
// missing `(` is refused here rather than folded onto a global lock.
pub const ERR_SYNCHRONIZED_REQUIRES_LOCK: &str =
    "`synchronized` requires a lock expression — write `synchronized (lock) { … }`";

// === Field ownership qualifier ===
// The type already says who owns a field, so a qualifier in front of it would
// say nothing the type does not: it is refused rather than accepted and ignored.
pub const ERR_FIELD_OWNERSHIP_QUALIFIER: &str = "`own` / `shared` is not a field qualifier — a field owns what its type says: `T`, `Shared<T>` or `Weak<T>`";

// === `drop` operand ===
// `drop` is a prefix statement like `return`: its operand follows it bare. A
// parenthesised operand is the call spelling of a function, refused so the
// language keeps one way to end an owned value's life.
pub const ERR_DROP_OPERAND_PARENTHESISED: &str =
    "`drop` takes its operand without parentheses — write `drop p;`";

// === Statement terminator ===
// The language has no automatic semicolon insertion: every statement ends with
// `;`. A missing terminator is a local error the parser recovers from, parsing the
// rest of the block rather than aborting it.
pub const ERR_EXPECTED_SEMICOLON: &str = "expected `;` to end the statement";
pub const HINT_EXPECTED_SEMICOLON: &str = "add a `;` after the statement";

// === `@derive(...)` desugaring ===
// One message per derivable trait's hand-written-collision case, plus the
// generic-class refusal. The "unknown trait" message is built dynamically from the
// registry (it lists the available set), so it has no constant here.
pub const ERR_DERIVE_ON_GENERIC_CLASS: &str = "@derive is not supported on a generic class yet";
pub const ERR_DERIVE_ON_EXCEPTION: &str =
    "@derive synthesises a trait's methods, and an exception implements no trait";
pub const ERR_DERIVE_ON_GENERIC_VALUE: &str =
    "@derive is not supported on a generic struct or enum yet";
pub const ERR_DERIVE_VALUE_TRAIT: &str =
    "a struct or an enum derives `Eq` and `Hashable`; other traits are derivable on a class only";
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

// === `dyn`, retired ===
/// `Trait`: the marker changed nothing, a trait name is already the type
/// of any value implementing it.
pub const ERR_DYN_IS_RETIRED: &str =
    "`dyn` is not written: a trait name is the type of any value implementing it";
pub const HINT_DYN_IS_RETIRED: &str = "write the trait name alone: `s : Shape`, `Shape[]`";

// === Trait impl blocks + `match type` arm ===
/// An `impl` block written inside a trait's body.
pub const ERR_IMPL_INSIDE_TRAIT: &str =
    "an `impl` block is written at module level, not inside a trait";
/// An `impl` whose trait is not followed by `for`.
pub const ERR_IMPL_EXPECTED_FOR: &str = "expected `for` and the type an `impl` block equips";
pub const HINT_IMPL_FORM: &str = "write `impl Trait for Type { fn method(self) : T { … } }` after \
    the trait; a type declared in this crate names the trait in its own header instead";
/// A free function whose name carries a trait path.
pub const ERR_QUALIFIED_FREE_FN: &str =
    "only a method of a type body names the trait it serves before its name";
pub const HINT_QUALIFIED_FREE_FN: &str = "write `fn Trait::method(self)` inside the class, struct \
    or enum that implements the trait, or `impl Trait for Type { … }` for a type declared elsewhere";
/// A method of an `impl` block closed by `;`.
pub const ERR_IMPL_METHOD_WITHOUT_BODY: &str = "a method of an `impl` block has a body";
pub const HINT_IMPL_METHOD_WITHOUT_BODY: &str =
    "write the body `{ … }`, or `{ unsupported \"why\" }` \
    for a method the type cannot offer";
pub const ERR_EXPECTED_SELF_IN_WHERE_GUARD: &str = "expected `Self` in a `_ where Self: …` guard";
// Shared by an impl-block method and a `match type` arm — both spell the
// compile-time failure branch `unsupported "msg"`.
pub const ERR_EXPECTED_MESSAGE_AFTER_UNSUPPORTED: &str =
    "expected a message string after `unsupported`";
// `=>` (canonical) or `->` (accepted alternative) introduces the body of a
// `match` / `match type` / trait-table / lambda arm.
pub const ERR_EXPECTED_ARM_ARROW: &str = "expected `=>` before the arm body";

// === `when` conditional-method block ===
pub const ERR_EXPECTED_METHOD_IN_WHEN: &str = "expected a method inside a `when` block";

// === Annotation placement ===
/// A construct an `@<name>` can be written before but that has no annotation
/// list in the AST: the annotation is refused rather than silently dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrphanAnnotationSite {
    WhenHeader,
    Constructor,
    Destructor,
    TraitMember,
    EnumVariant,
}

impl OrphanAnnotationSite {
    fn noun(self) -> &'static str {
        match self {
            OrphanAnnotationSite::WhenHeader => "a `when` block header",
            OrphanAnnotationSite::Constructor => "a constructor",
            OrphanAnnotationSite::Destructor => "a destructor",
            OrphanAnnotationSite::TraitMember => "a trait member",
            OrphanAnnotationSite::EnumVariant => "an enum variant",
        }
    }
}

/// The refusal of an annotation written before `site`.
pub fn annotation_has_no_destination(site: OrphanAnnotationSite) -> String {
    format!(
        "an annotation here has nowhere to attach: {} carries no annotation list",
        site.noun()
    )
}

// === Additional pattern and statement messages ===
pub const ERR_EXPECTED_PATTERN: &str = "Expected pattern";
pub const ERR_EXPECTED_MATCH_ARM_SEPARATOR: &str = "Expected ',' or ';' between match arms";
pub const ERR_EXPECTED_FOR_PATTERN: &str =
    "Expected identifier or destructuring pattern in for loop";

// === visibility ===
pub const ERR_UNKNOWN_VISIBILITY_SCOPE: &str =
    "expected `file`, `crate` or `derived` inside `pub(…)` — the three a `pub` narrows to";

// === variable declarations ===
/// A declaration that names neither `let`, `var` nor `const`. The retired bare
/// `name : T = v` and type-first `T name = v` spellings both parse as
/// *something*, so the refusal has to name the keyword rather than let a stray
/// parse error point at the wrong token.
pub const ERR_DECLARATION_NEEDS_KEYWORD: &str =
    "a declaration begins with `let` or `var` — write `let name : T = value`, or `var` if it is \
     reassigned afterwards";

/// `let mut name`. A binding the body reassigns is a `var`; `mut` says only
/// that a callee writes through a parameter.
pub const ERR_LET_MUT_IS_VAR: &str = "`let mut` is not a binding form";
pub const HINT_LET_MUT_IS_VAR: &str =
    "write `var name` for a binding the body reassigns; `mut` marks a parameter a callee writes \
     through";

/// A `const` written inside a function body. `const` declares a file-scope
/// constant; a binding is a `let`, and being immutable is what a `let` already
/// is.
pub const ERR_CONST_LOCAL_IS_LET: &str = "`const` is not a local-binding keyword";
pub const HINT_CONST_LOCAL_IS_LET: &str =
    "use `let` for a binding never reassigned, or `var` for one that is";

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
