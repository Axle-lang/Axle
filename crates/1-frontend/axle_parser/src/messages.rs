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

/// `new shared C(..)`: a spelling `share new C(..)` takes the place of.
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
pub const ERR_FOR_PATTERN_EXPECTED_CLOSE: &str = "expected a name in this `(…)` pattern";
pub const ERR_TRY_MUST_HAVE_CATCH: &str = "a `try` needs a `catch` or a `finally` block";
pub const PARSE_NESTING_TOO_DEEP: &str = "this expression or type is nested too deeply";
pub const HINT_NESTING_TOO_DEEP: &str =
    "bind the inner part to a `let`, or move it into a function of its own";
pub const PARSE_STATEMENT_NESTING_TOO_DEEP: &str = "these statements are nested too deeply";
pub const HINT_STATEMENT_NESTING_TOO_DEEP: &str =
    "move the inner block into a function of its own, or turn a long `else if` ladder into a `match`";
pub const PARSE_CHAIN_TOO_LONG: &str = "this chain of operators, calls or `[]` is too long";
pub const HINT_CHAIN_TOO_LONG: &str = "split it over several `let` bindings";

// === Field/struct messages ===
pub const ERR_EXPECTED_FUNCTION_IN_CLASS: &str = "expected a method";

// === Declaration messages ===
/// An enum that declares its own `from`, the name of the conversion every
/// payload-free enum receives.
pub const ERR_ENUM_FROM_DECLARED: &str =
    "an enum already has a `from(value)`, so it cannot declare another";
pub const HINT_ENUM_FROM_DECLARED: &str =
    "give your method another name; the existing `E::from(value)` gives the variant with that number, or `null`";

/// An enum's tag type written in its `:` list rather than after `as`.
pub const ERR_ENUM_BACKING_AFTER_COLON: &str =
    "the integer type of an enum is written after `as`, not after `:`";
pub const HINT_ENUM_BACKING_AFTER_COLON: &str = "write `enum Level as i8 { … }`; `:` introduces the traits, as in `enum Level as i8 : Area { … }`";

// === Type and interpolation messages ===
pub const ERR_EXPECTED_TYPE: &str = "expected a type";
pub const ERR_ARRAY_SIZE_NEGATIVE: &str = "the size of an array cannot be negative";
pub const ERR_ARRAY_SIZE_NOT_LITERAL: &str = "the size in an array type must be an integer literal";

pub const ERR_INTERPOLATION_IN_PATTERN: &str =
    "a pattern is a fixed text: a string with a `${…}` cannot be one";

/// "unexpected `<token>` after the expression in a `${…}` hole".
pub fn trailing_in_interpolation(found: &Token) -> String {
    format!("unexpected {found} after the expression inside `${{…}}`")
}

// === Annotation and use messages ===
pub const ERR_USE_EMPTY_GROUP: &str = "this `use` imports nothing: its `{}` is empty";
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
pub const ERR_WHERE_CLAUSES_UNIMPLEMENTED: &str = "`where` clauses are not supported";
pub const HINT_WHERE_CLAUSES: &str = "write the bound on the type parameter: `fn f<T : Trait>(…)`";

// === `await all` ===
pub const ERR_AWAIT_ALL: &str = "`await all` does not exist";
pub const HINT_AWAIT_ALL: &str = "write `await Future::all(futures)`";

// === `static` where there is nothing for it to modify ===
// A struct has no class behind it and an enum variant is not storage, so
// the modifier is refused rather than consumed and dropped.
pub const ERR_STATIC_ON_STRUCT_FIELD: &str =
    "a struct has no `static` fields; declare the value in a class, or as a top-level `const`";

pub const ERR_STATIC_ON_ENUM_VARIANT: &str = "an enum variant cannot be `static`; remove the word";

// === `extern "<abi>"` marker ===
// The ABI string is part of the marker: it decides the calling convention and the
// record layout, and a defaulted one would be a silent guess at the one boundary
// where a wrong guess is unrecoverable.
pub const ERR_EXTERN_ABI_MISSING: &str = "`extern` must be followed by `\"C\"`";
pub const HINT_EXTERN_ABI: &str = "write `extern \"C\"`, the only convention supported";

/// The refusal for an ABI spelling no calling convention answers to.
/// Echoes the spelling back so the reader sees their own typo.
pub fn extern_abi_unknown(spelling: &str) -> String {
    format!("`extern \"{spelling}\"` is not supported")
}

// In type position the marker governs a function type and nothing else: a
// record's layout is declared where the record is, and a scalar has one
// representation on both sides. Naming that is cheaper than letting the
// tuple branch report a missing `=>` three tokens later.
pub const ERR_EXTERN_TYPE_NOT_A_FUNCTION: &str =
    "`extern \"C\"` in a type must be followed by a function type";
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
pub const ERR_NATIVE_IS_NOT_A_KEYWORD: &str = "`native` is not a keyword: write `extern \"C\"`";

/// The other retired word, refused ahead of a declaration and of a block.
pub const RETIRED_ASYNC_SPELLING: &str = "async";
pub const ERR_ASYNC_IS_NOT_A_KEYWORD: &str = "`async` is not a keyword: any function may wait";
pub const HINT_ASYNC_FN: &str =
    "write `fn f(…)`, call it with `f(…)`, and launch it with `spawn f(…)`, which gives a `Future<T>`";
pub const HINT_ASYNC_BLOCK: &str =
    "put the statements in a function and launch it with `spawn f(…)`";
pub const HINT_ASYNC_DECLARATION: &str = "remove `async`";

/// The retired modifier of `new shared C(..)`.
pub const RETIRED_SHARED_SPELLING: &str = "shared";

// === Expression messages ===
pub const ERR_UNEXPECTED_POSTFIX: &str = "unexpected operator after this expression";
// A postfix `!` is the reserved surface for capturing a fallible expression's
// outcome into a `Result`-like value; that carrier is not built, so a trailing `!`
// gets a signposted message instead of the generic "expected `;`".
pub const ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED: &str = "`!` after an expression is not supported";
pub const HINT_POSTFIX_BANG_CAPTURE: &str =
    "handle the exception with `f() catch e : IOException { … }`, or with a `try` statement";
pub const ERR_POSTFIX_QUESTION_UNSUPPORTED: &str = "`?` does not pass an exception on";
pub const HINT_POSTFIX_QUESTION: &str =
    "remove the `?`: an exception reaches the caller by itself when the function declares it after `!`";
pub const ERR_TUPLE_INDEX_TOO_LARGE: &str = "no tuple has an element with this number";
pub const ERR_TUPLE_CHAINED_ACCESS_AMBIGUOUS: &str =
    "`x.0.1` reads `0.1` as a decimal number: write `(x.0).1`";
pub const ERR_EXPECTED_LAMBDA_PARAM_NAME: &str = "expected the name of a lambda parameter";
pub const ERR_NOT_A_LAMBDA: &str = "this is not a lambda";

// === `synchronized` lock ===
// The lock expression is part of the statement's shape, not a decoration:
// a key-less block would share one implicit mutex with every other, so a
// missing `(` is refused here rather than folded onto a global lock.
pub const ERR_SYNCHRONIZED_REQUIRES_LOCK: &str =
    "`synchronized` needs the object to lock: write `synchronized (lock) { … }`";

// === Field ownership qualifier ===
// The type already says who owns a field, so a qualifier in front of it would
// say nothing the type does not: it is refused rather than accepted and ignored.
pub const ERR_FIELD_OWNERSHIP_QUALIFIER: &str = "`own` and `shared` are not written on a field: its type says who owns the value, with `T`, `Shared<T>` or `Weak<T>`";

// === `drop` operand ===
// `drop` is a prefix statement like `return`: its operand follows it bare. A
// parenthesised operand is the call spelling of a function, refused so the
// language keeps one way to end an owned value's life.
pub const ERR_DROP_OPERAND_PARENTHESISED: &str = "`drop` is written without parentheses: `drop p;`";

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
pub const ERR_DERIVE_ON_GENERIC_CLASS: &str = "`@derive` is not supported on a generic class";
pub const ERR_DERIVE_ON_EXCEPTION: &str =
    "an exception cannot use `@derive`, because it declares no trait";
pub const ERR_DERIVE_ON_GENERIC_VALUE: &str =
    "`@derive` is not supported on a generic struct or enum";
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

// === Bounded integer types `i32<0..28>` ===
/// A bound of a bounded integer type that is neither a literal nor a name.
pub const ERR_TYPE_BOUND_EXPECTED: &str =
    "expected an integer, or the name of an integer constant, as a bound";
/// The two bounds of a bounded integer type are not separated by `..` / `..=`.
pub const ERR_TYPE_BOUND_RANGE_EXPECTED: &str = "expected a range between `<` and `>`";
/// The hint that spells both forms.
pub const HINT_TYPE_BOUND_RANGE: &str =
    "write `i32<0..28>` (28 excluded) or `i32<0..=27>` (27 included)";

// === Trait impl blocks + `match type` arm ===
/// An `impl` block written inside a trait's body.
pub const ERR_IMPL_INSIDE_TRAIT: &str =
    "an `impl` block is written at the top level, not inside a trait";
/// An `impl` whose trait is not followed by `for`.
pub const ERR_IMPL_EXPECTED_FOR: &str = "expected `for` and a type after the trait of this `impl`";
pub const HINT_IMPL_FORM: &str = "write `impl Trait for Type { fn method(self) : T { … } }` after \
    the trait; a type declared in this crate names the trait in its own header instead";
/// A free function whose name carries a trait path.
pub const ERR_QUALIFIED_FREE_FN: &str = "only a method can carry the name of a trait";
pub const HINT_QUALIFIED_FREE_FN: &str = "write `fn Trait::method(self)` inside the class, struct \
    or enum that declares the trait, or `impl Trait for Type { … }` for a type declared elsewhere";
/// A method of an `impl` block closed by `;`.
pub const ERR_IMPL_METHOD_WITHOUT_BODY: &str = "a method of an `impl` block needs a body";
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
    format!("{} cannot carry an annotation", site.noun())
}

// === Additional pattern and statement messages ===
pub const ERR_EXPECTED_PATTERN: &str = "expected a pattern";
pub const ERR_EXPECTED_MATCH_ARM_SEPARATOR: &str = "expected `,` or `;` between two `match` arms";
pub const ERR_EXPECTED_FOR_PATTERN: &str = "expected a name or a `(a, b)` pattern in this `for`";

// === visibility ===
pub const ERR_UNKNOWN_VISIBILITY_SCOPE: &str =
    "expected `file`, `crate` or `derived` inside `pub(…)`";

// === variable declarations ===
/// A declaration that names neither `let`, `var` nor `const`. The retired bare
/// `name : T = v` and type-first `T name = v` spellings both parse as
/// *something*, so the refusal has to name the keyword rather than let a stray
/// parse error point at the wrong token.
pub const ERR_DECLARATION_NEEDS_KEYWORD: &str = "a declaration begins with `let` or `var`";

/// The declaration that answers [`ERR_DECLARATION_NEEDS_KEYWORD`].
pub fn hint_declaration_needs_keyword(name: &str) -> String {
    format!("write `let {name} : T = value`, or `var {name}` if it is reassigned afterwards")
}

/// A statement whose first word is one letter or two away from a keyword.
pub fn misspelled_keyword(word: &str) -> String {
    format!("`{word}` does not begin a statement")
}

/// The keyword that answers [`misspelled_keyword`].
pub fn hint_misspelled_keyword(keyword: &str) -> String {
    format!("did you mean `{keyword}`?")
}

/// A parameter written `Type name`.
pub fn type_before_parameter(name: &str) -> String {
    format!("the type of the parameter `{name}` comes after its name")
}

/// The spelling that answers [`type_before_parameter`].
pub fn hint_type_before_parameter(name: &str, ty: &str) -> String {
    format!("write `{name} : {ty}`")
}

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

mod foreign_spellings;
pub use foreign_spellings::*;

mod constructors;
pub use constructors::*;

mod receivers;
pub use receivers::*;
