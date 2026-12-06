package dev.axle.jetbrains.lexer

/**
 * The reserved words, mirroring `axle_lexer::keywords::KEYWORDS`. A test compares this list with the
 * compiler's, so a new keyword cannot reach the language without reaching the fallback highlighter.
 */
object AxleKeywords {
    /** `true`, `false`, `null` and `void`: highlighted as constants, not as control words. */
    val CONSTANTS: Set<String> = setOf("true", "false", "null", "void")

    /** The primitive type spellings. */
    val PRIMITIVE_TYPES: Set<String> = setOf(
        "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "f32", "f64", "bool", "char", "string",
    )

    /** The words that say who owns a value or who may write it. */
    val OWNERSHIP: Set<String> = setOf("own", "mut", "var", "drop")

    /** Every other reserved word. */
    val WORDS: Set<String> = setOf(
        "fn", "const", "let", "class", "struct", "trait", "enum", "type", "exception",
        "if", "else", "for", "while", "do", "match", "break", "continue", "return",
        "static", "extern", "dyn", "pub",
        "new", "self", "super", "constructor",
        "sizeof", "offsetof", "defer", "ptr", "unsafe",
        "spawn", "async", "await", "readonly", "synchronized",
        "try", "catch", "throw", "finally", "use", "as", "is", "of",
    )

    /** The whole reserved set, as the compiler lists it. */
    val ALL: Set<String> = CONSTANTS + PRIMITIVE_TYPES + OWNERSHIP + WORDS
}
