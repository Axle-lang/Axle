package dev.axle.jetbrains.lsp

import com.intellij.openapi.editor.DefaultLanguageHighlighterColors as Defaults
import com.intellij.openapi.editor.colors.TextAttributesKey

/**
 * The server's semantic-token legend (21 types, 11 modifiers) mapped onto IDE colours. The table follows
 * the `semanticTokenScopes` of the VS Code extension so both editors colour a token alike.
 */
object AxleSemanticColors {
    private fun key(name: String, fallback: TextAttributesKey) =
        TextAttributesKey.createTextAttributesKey("AXLE_SEM_$name", fallback)

    private val TYPE = key("TYPE", Defaults.CLASS_NAME)
    private val CLASS = key("CLASS", Defaults.CLASS_NAME)
    private val STRUCT = key("STRUCT", Defaults.CLASS_NAME)
    private val INTERFACE = key("INTERFACE", Defaults.INTERFACE_NAME)
    private val ENUM = key("ENUM", Defaults.CLASS_NAME)
    private val ENUM_MEMBER = key("ENUM_MEMBER", Defaults.CONSTANT)
    private val TYPE_PARAMETER = key("TYPE_PARAMETER", Defaults.CLASS_NAME)
    private val NAMESPACE = key("NAMESPACE", Defaults.CLASS_NAME)
    private val BUILTIN_TYPE = key("BUILTIN_TYPE", Defaults.KEYWORD)
    private val FUNCTION = key("FUNCTION", Defaults.FUNCTION_DECLARATION)
    private val FUNCTION_STATIC = key("FUNCTION_STATIC", Defaults.STATIC_METHOD)
    private val METHOD = key("METHOD", Defaults.INSTANCE_METHOD)
    private val PARAMETER = key("PARAMETER", Defaults.PARAMETER)
    private val VARIABLE = key("VARIABLE", Defaults.LOCAL_VARIABLE)
    private val PROPERTY = key("PROPERTY", Defaults.INSTANCE_FIELD)
    private val CONSTANT = key("CONSTANT", Defaults.CONSTANT)
    private val SELF_KEYWORD = key("SELF_KEYWORD", Defaults.KEYWORD)
    private val BOOLEAN = key("BOOLEAN", Defaults.KEYWORD)
    private val NULL_LITERAL = key("NULL_LITERAL", Defaults.KEYWORD)
    private val KEYWORD = key("KEYWORD", Defaults.KEYWORD)
    private val CONTROL_FLOW = key("CONTROL_FLOW", Defaults.KEYWORD)
    private val UNSAFE = key("UNSAFE", Defaults.KEYWORD)
    private val OWNERSHIP = key("OWNERSHIP", Defaults.KEYWORD)
    private val CLASS_ABSTRACT = key("CLASS_ABSTRACT", Defaults.CLASS_NAME)
    private val METHOD_ABSTRACT = key("METHOD_ABSTRACT", Defaults.INSTANCE_METHOD)
    private val VARIABLE_MUTABLE = key("VARIABLE_MUTABLE", Defaults.LOCAL_VARIABLE)
    private val PARAMETER_MUTABLE = key("PARAMETER_MUTABLE", Defaults.PARAMETER)
    private val PROPERTY_MUTABLE = key("PROPERTY_MUTABLE", Defaults.INSTANCE_FIELD)
    private val DECORATOR = key("DECORATOR", Defaults.METADATA)
    private val STRING = key("STRING", Defaults.STRING)
    private val NUMBER = key("NUMBER", Defaults.NUMBER)

    /** The colour of one token, or null to leave the fallback lexer's colour in place. */
    fun of(tokenType: String, modifiers: List<String>): TextAttributesKey? {
        val readonly = "readonly" in modifiers
        val static = "static" in modifiers
        val mutable = "mutable" in modifiers
        val abstract = "abstract" in modifiers
        return when (tokenType) {
            "namespace" -> NAMESPACE
            "type" -> TYPE
            "class" -> if (abstract) CLASS_ABSTRACT else CLASS
            "struct" -> STRUCT
            "interface" -> INTERFACE
            "enum" -> ENUM
            "enumMember" -> ENUM_MEMBER
            "typeParameter" -> TYPE_PARAMETER
            "builtinType" -> BUILTIN_TYPE
            "function" -> if (static) FUNCTION_STATIC else FUNCTION
            "method" -> when {
                static -> FUNCTION_STATIC
                abstract -> METHOD_ABSTRACT
                else -> METHOD
            }
            "parameter" -> if (mutable) PARAMETER_MUTABLE else PARAMETER
            "variable" -> when {
                readonly -> CONSTANT
                mutable -> VARIABLE_MUTABLE
                else -> VARIABLE
            }
            "property" -> when {
                readonly -> CONSTANT
                mutable -> PROPERTY_MUTABLE
                else -> PROPERTY
            }
            "selfKeyword" -> SELF_KEYWORD
            "boolean" -> BOOLEAN
            "nullLiteral" -> NULL_LITERAL
            "keyword" -> when {
                "unsafe" in modifiers -> UNSAFE
                "ownership" in modifiers -> OWNERSHIP
                "controlFlow" in modifiers -> CONTROL_FLOW
                else -> KEYWORD
            }
            "decorator" -> DECORATOR
            "string" -> STRING
            "number" -> NUMBER
            else -> null
        }
    }
}
