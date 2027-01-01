package dev.axle.jetbrains.lexer

/**
 * The reserved words, mirroring `axle_lexer::keywords::KEYWORDS`. A test compares this list with the
 * compiler's, so a new keyword cannot reach the language without reaching the fallback highlighter.
 */
object AxleKeywords {
    /** The spellings of the types the language provides; `void` is the one that holds nothing. */
    val PRIMITIVE_TYPES: Set<String> = setOf(
        "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "f32", "f64", "bool", "char", "string", "void",
    )

    /** The word that lifts a check, which has a colour of its own. */
    const val UNSAFE: String = "unsafe"

    /** Every other reserved word. */
    val WORDS: Set<String> = setOf(
        "fn", "const", "let", "class", "struct", "trait", "enum", "type", "exception",
        "if", "else", "for", "while", "do", "match", "break", "continue", "return",
        "static", "extern", "pub",
        "new", "self", "super",
        "sizeof", "offsetof", "defer", "ptr",
        "spawn", "await", "readonly", "synchronized",
        "try", "catch", "throw", "finally", "use", "as", "is", "of",
        "true", "false", "null", "own", "mut", "var", "drop",
    )

    /** The words that are keywords in front of a name and ordinary names anywhere else. */
    val CONTEXTUAL: Set<String> = setOf(
        "impl", "extends", "when", "where", "not", "share", "unshare", "downgrade", "upgrade", "copy",
    )

    /** The whole reserved set, as the compiler lists it. */
    val ALL: Set<String> = PRIMITIVE_TYPES + WORDS + UNSAFE
}
