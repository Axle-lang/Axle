package dev.axle.jetbrains.lexer

import com.intellij.psi.tree.IElementType
import dev.axle.jetbrains.language.AxleLanguage

/** A token kind of the fallback lexer. Distinct instances per kind so highlighters can key on identity. */
class AxleTokenType(debugName: String) : IElementType(debugName, AxleLanguage)

/** The token kinds the fallback highlighter tells apart. */
object AxleTokenTypes {
    val LINE_COMMENT = AxleTokenType("LINE_COMMENT")
    val BLOCK_COMMENT = AxleTokenType("BLOCK_COMMENT")
    val DOC_COMMENT = AxleTokenType("DOC_COMMENT")
    val DOC_TAG = AxleTokenType("DOC_TAG")
    val STRING = AxleTokenType("STRING")
    val CHAR = AxleTokenType("CHAR")
    val NUMBER = AxleTokenType("NUMBER")
    val KEYWORD = AxleTokenType("KEYWORD")
    val UNSAFE = AxleTokenType("UNSAFE")
    val PRIMITIVE_TYPE = AxleTokenType("PRIMITIVE_TYPE")
    val ANNOTATION = AxleTokenType("ANNOTATION")
    val IDENTIFIER = AxleTokenType("IDENTIFIER")
    val FUNCTION_NAME = AxleTokenType("FUNCTION_NAME")
    val TYPE_NAME = AxleTokenType("TYPE_NAME")
    val CONSTANT_NAME = AxleTokenType("CONSTANT_NAME")
    val FIELD_NAME = AxleTokenType("FIELD_NAME")
    val MODULE_NAME = AxleTokenType("MODULE_NAME")

    /** The `${` that opens code in a string, and the `}` that closes it. */
    val HOLE_START = AxleTokenType("HOLE_START")
    val HOLE_END = AxleTokenType("HOLE_END")
    val OPERATOR = AxleTokenType("OPERATOR")
    val LPAREN = AxleTokenType("LPAREN")
    val RPAREN = AxleTokenType("RPAREN")
    val LBRACE = AxleTokenType("LBRACE")
    val RBRACE = AxleTokenType("RBRACE")
    val LBRACKET = AxleTokenType("LBRACKET")
    val RBRACKET = AxleTokenType("RBRACKET")
    val COMMA = AxleTokenType("COMMA")
    val SEMICOLON = AxleTokenType("SEMICOLON")
    val DOT = AxleTokenType("DOT")

    /** Every kind that only separates or combines others. */
    val PUNCTUATION: Set<IElementType> = setOf(
        OPERATOR, LPAREN, RPAREN, LBRACE, RBRACE, LBRACKET, RBRACKET, COMMA, SEMICOLON, DOT, HOLE_START, HOLE_END,
    )
}
