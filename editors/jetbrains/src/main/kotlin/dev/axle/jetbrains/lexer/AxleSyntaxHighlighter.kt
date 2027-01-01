package dev.axle.jetbrains.lexer

import com.intellij.lexer.Lexer
import com.intellij.openapi.editor.DefaultLanguageHighlighterColors as Defaults
import com.intellij.openapi.editor.HighlighterColors
import com.intellij.openapi.editor.colors.TextAttributesKey
import com.intellij.openapi.fileTypes.SyntaxHighlighterBase
import com.intellij.openapi.fileTypes.SyntaxHighlighterFactory
import com.intellij.openapi.project.Project
import com.intellij.openapi.vfs.VirtualFile
import com.intellij.psi.TokenType
import com.intellij.psi.tree.IElementType

/**
 * One key per role of `editors/palette.json`, which the schemes give their colours. The fallback lexer and
 * the semantic tokens of the server paint with the same keys, so a word keeps its colour when the server
 * answers. Each key falls back to a standard IDE colour.
 */
object AxleColors {
    val VARIABLE = key("AXLE_VARIABLE", Defaults.LOCAL_VARIABLE)
    val FIELD = key("AXLE_FIELD", Defaults.INSTANCE_FIELD)
    val CONSTANT = key("AXLE_CONSTANT", Defaults.CONSTANT)
    val NUMBER = key("AXLE_NUMBER", Defaults.NUMBER)
    val FUNCTION = key("AXLE_FUNCTION", Defaults.FUNCTION_DECLARATION)
    val TYPE = key("AXLE_TYPE", Defaults.CLASS_NAME)
    val TRAIT = key("AXLE_TRAIT", Defaults.INTERFACE_NAME)
    val NAMESPACE = key("AXLE_NAMESPACE", Defaults.IDENTIFIER)
    val KEYWORD = key("AXLE_KEYWORD", Defaults.KEYWORD)
    val UNSAFE = key("AXLE_UNSAFE", Defaults.KEYWORD)
    val ANNOTATION = key("AXLE_ANNOTATION", Defaults.METADATA)
    val STRING = key("AXLE_STRING", Defaults.STRING)
    val PUNCTUATION = key("AXLE_PUNCTUATION", Defaults.OPERATION_SIGN)
    val COMMENT = key("AXLE_COMMENT", Defaults.LINE_COMMENT)
    val DOC_COMMENT = key("AXLE_DOC_COMMENT", Defaults.DOC_COMMENT)
    val DOC_TAG = key("AXLE_DOC_TAG", Defaults.DOC_COMMENT_TAG)

    private fun key(name: String, fallback: TextAttributesKey) =
        TextAttributesKey.createTextAttributesKey(name, fallback)
}

/** Colours a file from [AxleLexer] tokens. */
class AxleSyntaxHighlighter : SyntaxHighlighterBase() {
    override fun getHighlightingLexer(): Lexer = AxleLexer()

    override fun getTokenHighlights(tokenType: IElementType?): Array<TextAttributesKey> {
        val key = when (tokenType) {
            AxleTokenTypes.IDENTIFIER -> AxleColors.VARIABLE
            AxleTokenTypes.FIELD_NAME -> AxleColors.FIELD
            AxleTokenTypes.CONSTANT_NAME -> AxleColors.CONSTANT
            AxleTokenTypes.FUNCTION_NAME -> AxleColors.FUNCTION
            AxleTokenTypes.TYPE_NAME, AxleTokenTypes.PRIMITIVE_TYPE -> AxleColors.TYPE
            AxleTokenTypes.MODULE_NAME -> AxleColors.NAMESPACE
            AxleTokenTypes.KEYWORD -> AxleColors.KEYWORD
            AxleTokenTypes.UNSAFE -> AxleColors.UNSAFE
            AxleTokenTypes.ANNOTATION -> AxleColors.ANNOTATION
            AxleTokenTypes.STRING, AxleTokenTypes.CHAR -> AxleColors.STRING
            AxleTokenTypes.NUMBER -> AxleColors.NUMBER
            AxleTokenTypes.LINE_COMMENT, AxleTokenTypes.BLOCK_COMMENT -> AxleColors.COMMENT
            AxleTokenTypes.DOC_COMMENT -> AxleColors.DOC_COMMENT
            AxleTokenTypes.DOC_TAG -> AxleColors.DOC_TAG
            in AxleTokenTypes.PUNCTUATION -> AxleColors.PUNCTUATION
            TokenType.BAD_CHARACTER -> HighlighterColors.BAD_CHARACTER
            else -> return emptyArray()
        }
        return arrayOf(key)
    }
}

/** Registers [AxleSyntaxHighlighter] for the Axle language. */
class AxleSyntaxHighlighterFactory : SyntaxHighlighterFactory() {
    override fun getSyntaxHighlighter(project: Project?, virtualFile: VirtualFile?) = AxleSyntaxHighlighter()
}
