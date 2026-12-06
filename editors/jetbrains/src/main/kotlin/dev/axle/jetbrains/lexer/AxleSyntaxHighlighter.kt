package dev.axle.jetbrains.lexer

import com.intellij.lexer.Lexer
import com.intellij.openapi.editor.DefaultLanguageHighlighterColors as Defaults
import com.intellij.openapi.editor.colors.TextAttributesKey
import com.intellij.openapi.fileTypes.SyntaxHighlighterBase
import com.intellij.openapi.fileTypes.SyntaxHighlighterFactory
import com.intellij.openapi.project.Project
import com.intellij.openapi.vfs.VirtualFile
import com.intellij.psi.TokenType
import com.intellij.psi.tree.IElementType

/** The colours the fallback lexer paints; every key falls back to a standard IDE colour. */
object AxleColors {
    val LINE_COMMENT = key("AXLE_LINE_COMMENT", Defaults.LINE_COMMENT)
    val BLOCK_COMMENT = key("AXLE_BLOCK_COMMENT", Defaults.BLOCK_COMMENT)
    val DOC_COMMENT = key("AXLE_DOC_COMMENT", Defaults.DOC_COMMENT)
    val STRING = key("AXLE_STRING", Defaults.STRING)
    val NUMBER = key("AXLE_NUMBER", Defaults.NUMBER)
    val KEYWORD = key("AXLE_KEYWORD", Defaults.KEYWORD)
    val FUNCTION_NAME = key("AXLE_FUNCTION", Defaults.FUNCTION_DECLARATION)
    val OWNERSHIP = key("AXLE_OWNERSHIP", Defaults.KEYWORD)
    val PRIMITIVE_TYPE = key("AXLE_PRIMITIVE_TYPE", Defaults.KEYWORD)
    val CONSTANT = key("AXLE_CONSTANT", Defaults.KEYWORD)
    val ANNOTATION = key("AXLE_ANNOTATION", Defaults.METADATA)
    val OPERATOR = key("AXLE_OPERATOR", Defaults.OPERATION_SIGN)
    val PAREN = key("AXLE_PAREN", Defaults.PARENTHESES)
    val BRACE = key("AXLE_BRACE", Defaults.BRACES)
    val BRACKET = key("AXLE_BRACKET", Defaults.BRACKETS)
    val COMMA = key("AXLE_COMMA", Defaults.COMMA)
    val SEMICOLON = key("AXLE_SEMICOLON", Defaults.SEMICOLON)
    val DOT = key("AXLE_DOT", Defaults.DOT)
    val BAD = key("AXLE_BAD", com.intellij.openapi.editor.HighlighterColors.BAD_CHARACTER)

    private fun key(name: String, fallback: TextAttributesKey) =
        TextAttributesKey.createTextAttributesKey(name, fallback)
}

/** Colours a file from [AxleLexer] tokens. */
class AxleSyntaxHighlighter : SyntaxHighlighterBase() {
    override fun getHighlightingLexer(): Lexer = AxleLexer()

    override fun getTokenHighlights(tokenType: IElementType?): Array<TextAttributesKey> {
        val key = when (tokenType) {
            AxleTokenTypes.LINE_COMMENT -> AxleColors.LINE_COMMENT
            AxleTokenTypes.BLOCK_COMMENT -> AxleColors.BLOCK_COMMENT
            AxleTokenTypes.DOC_COMMENT -> AxleColors.DOC_COMMENT
            AxleTokenTypes.STRING, AxleTokenTypes.CHAR -> AxleColors.STRING
            AxleTokenTypes.NUMBER -> AxleColors.NUMBER
            AxleTokenTypes.KEYWORD -> AxleColors.KEYWORD
            AxleTokenTypes.OWNERSHIP -> AxleColors.OWNERSHIP
            AxleTokenTypes.FUNCTION_NAME -> AxleColors.FUNCTION_NAME
            AxleTokenTypes.PRIMITIVE_TYPE -> AxleColors.PRIMITIVE_TYPE
            AxleTokenTypes.CONSTANT -> AxleColors.CONSTANT
            AxleTokenTypes.ANNOTATION -> AxleColors.ANNOTATION
            AxleTokenTypes.OPERATOR -> AxleColors.OPERATOR
            AxleTokenTypes.LPAREN, AxleTokenTypes.RPAREN -> AxleColors.PAREN
            AxleTokenTypes.LBRACE, AxleTokenTypes.RBRACE -> AxleColors.BRACE
            AxleTokenTypes.LBRACKET, AxleTokenTypes.RBRACKET -> AxleColors.BRACKET
            AxleTokenTypes.COMMA -> AxleColors.COMMA
            AxleTokenTypes.SEMICOLON -> AxleColors.SEMICOLON
            AxleTokenTypes.DOT -> AxleColors.DOT
            TokenType.BAD_CHARACTER -> AxleColors.BAD
            else -> return emptyArray()
        }
        return arrayOf(key)
    }
}

/** Registers [AxleSyntaxHighlighter] for the Axle language. */
class AxleSyntaxHighlighterFactory : SyntaxHighlighterFactory() {
    override fun getSyntaxHighlighter(project: Project?, virtualFile: VirtualFile?) = AxleSyntaxHighlighter()
}
