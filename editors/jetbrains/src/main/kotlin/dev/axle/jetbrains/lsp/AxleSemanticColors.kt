package dev.axle.jetbrains.lsp

import com.intellij.openapi.editor.colors.TextAttributesKey
import dev.axle.jetbrains.lexer.AxleColors

/**
 * The role of each semantic token of the server, in the keys the fallback lexer paints with. A modifier
 * changes the colour only when it changes what the word is: one thing has one colour, declared, read or
 * written.
 */
object AxleSemanticColors {
    /** The colour of one token, or null to leave the one of the fallback lexer. */
    fun of(tokenType: String, modifiers: List<String>): TextAttributesKey? = when (tokenType) {
        "variable" -> if ("readonly" in modifiers) AxleColors.CONSTANT else AxleColors.VARIABLE
        "parameter" -> AxleColors.VARIABLE
        "property" -> AxleColors.FIELD
        "enumMember" -> AxleColors.CONSTANT
        "number" -> AxleColors.NUMBER
        "function", "method" -> AxleColors.FUNCTION
        "type", "class", "struct", "enum", "typeParameter", "builtinType" -> AxleColors.TYPE
        "interface" -> AxleColors.TRAIT
        "namespace" -> AxleColors.NAMESPACE
        "keyword" -> if ("unsafe" in modifiers) AxleColors.UNSAFE else AxleColors.KEYWORD
        "selfKeyword", "boolean", "nullLiteral" -> AxleColors.KEYWORD
        "decorator" -> AxleColors.ANNOTATION
        "string" -> AxleColors.STRING
        else -> null
    }
}
