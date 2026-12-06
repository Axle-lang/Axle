package dev.axle.jetbrains.lexer

import com.intellij.psi.tree.IElementType
import dev.axle.jetbrains.language.AxleLanguage

/** A token kind of the fallback lexer. Distinct instances per kind so highlighters can key on identity. */
class AxleTokenType(debugName: String) : IElementType(debugName, AxleLanguage)

/** The token kinds the fallback highlighter tells apart; semantic tokens refine them once the server answers. */
object AxleTokenTypes {
    val LINE_COMMENT = AxleTokenType("LINE_COMMENT")
    val BLOCK_COMMENT = AxleTokenType("BLOCK_COMMENT")
    val DOC_COMMENT = AxleTokenType("DOC_COMMENT")
    val STRING = AxleTokenType("STRING")
    val CHAR = AxleTokenType("CHAR")
    val NUMBER = AxleTokenType("NUMBER")
    val KEYWORD = AxleTokenType("KEYWORD")
    val OWNERSHIP = AxleTokenType("OWNERSHIP")
    val PRIMITIVE_TYPE = AxleTokenType("PRIMITIVE_TYPE")
    val CONSTANT = AxleTokenType("CONSTANT")
    val ANNOTATION = AxleTokenType("ANNOTATION")
    val IDENTIFIER = AxleTokenType("IDENTIFIER")
    val FUNCTION_NAME = AxleTokenType("FUNCTION_NAME")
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
}
