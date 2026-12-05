package dev.axle.jetbrains

import com.google.gson.JsonObject
import com.google.gson.JsonParser
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

/**
 * The JetBrains colour schemes and the VS Code themes are one palette. Each IDE key is bound here to the
 * VS Code role it must equal, so a colour changed on one side without the other reddens the build.
 */
class AxleColorParityTest {
    private val semantic = "semantic"
    private val token = "token"

    /** IDE key -> (kind, VS Code name, italic, underline). */
    private val contract: Map<String, Triple<Pair<String, String>, Boolean, Boolean>> = buildMap {
        fun bind(keys: List<String>, kind: String, name: String, italic: Boolean = false, underline: Boolean = false) {
            keys.forEach { put(it, Triple(kind to name, italic, underline)) }
        }
        bind(listOf("TYPE", "CLASS", "STRUCT", "ENUM", "NAMESPACE", "BUILTIN_TYPE").map { "AXLE_SEM_$it" } + "AXLE_PRIMITIVE_TYPE", semantic, "type")
        bind(listOf("INTERFACE", "TYPE_PARAMETER", "CLASS_ABSTRACT").map { "AXLE_SEM_$it" }, semantic, "type", italic = true)
        bind(listOf("FUNCTION", "FUNCTION_STATIC", "METHOD").map { "AXLE_SEM_$it" }, semantic, "function")
        bind(listOf("AXLE_SEM_METHOD_ABSTRACT"), semantic, "function", italic = true)
        bind(listOf("VARIABLE", "PARAMETER", "PROPERTY").map { "AXLE_SEM_$it" }, semantic, "variable")
        bind(listOf("VARIABLE_MUTABLE", "PARAMETER_MUTABLE", "PROPERTY_MUTABLE").map { "AXLE_SEM_$it" }, semantic, "variable", underline = true)
        bind(listOf("CONSTANT", "ENUM_MEMBER").map { "AXLE_SEM_$it" }, semantic, "variable.readonly")
        bind(listOf("KEYWORD", "SELF_KEYWORD", "BOOLEAN", "NULL_LITERAL").map { "AXLE_SEM_$it" } + listOf("AXLE_KEYWORD", "AXLE_CONSTANT"), semantic, "keyword")
        bind(listOf("AXLE_SEM_CONTROL_FLOW"), semantic, "keyword.controlFlow")
        bind(listOf("AXLE_SEM_UNSAFE"), semantic, "keyword.unsafe")
        bind(listOf("AXLE_SEM_DECORATOR", "AXLE_ANNOTATION"), semantic, "decorator")
        bind(listOf("AXLE_SEM_STRING", "AXLE_STRING"), semantic, "string")
        bind(listOf("AXLE_SEM_NUMBER", "AXLE_NUMBER"), semantic, "number")
        bind(listOf("AXLE_LINE_COMMENT", "AXLE_BLOCK_COMMENT"), token, "comment")
        bind(listOf("AXLE_DOC_COMMENT"), token, "comment.line.documentation")
        bind(listOf("OPERATOR", "PAREN", "BRACE", "BRACKET", "COMMA", "SEMICOLON", "DOT").map { "AXLE_$it" }, token, "keyword.operator")
    }

    private fun repoFile(path: String): File {
        var dir: File? = File("").absoluteFile
        while (dir != null) {
            val candidate = File(dir, path)
            if (candidate.isFile) return candidate
            dir = dir.parentFile
        }
        error("$path not found")
    }

    private fun vscodeColor(theme: JsonObject, kind: String, name: String): String {
        if (kind == semantic) {
            val value = theme.getAsJsonObject("semanticTokenColors").get(name)
            val color = if (value.isJsonObject) value.asJsonObject.get("foreground").asString else value.asString
            return color.removePrefix("#").uppercase()
        }
        for (rule in theme.getAsJsonArray("tokenColors")) {
            val scopes = rule.asJsonObject.get("scope").asJsonArray.map { it.asString }
            if (name in scopes) return rule.asJsonObject.getAsJsonObject("settings").get("foreground").asString.removePrefix("#").uppercase()
        }
        error("no VS Code rule for $name")
    }

    private fun scheme(file: File): Map<String, Map<String, String>> {
        val document = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file)
        val options = document.documentElement.getElementsByTagName("option")
        val out = mutableMapOf<String, MutableMap<String, String>>()
        var current: MutableMap<String, String>? = null
        for (i in 0 until options.length) {
            val element = options.item(i) as org.w3c.dom.Element
            val name = element.getAttribute("name")
            if (element.parentNode.nodeName == "list") {
                current = mutableMapOf()
                out[name] = current
            } else {
                current?.put(name, element.getAttribute("value"))
            }
        }
        return out
    }

    private fun check(theme: String, xml: String) {
        val vscode = JsonParser.parseString(repoFile("editors/vscode/themes/$theme").readText()).asJsonObject
        val ide = scheme(repoFile("editors/jetbrains/src/main/resources/colorSchemes/$xml"))
        assertEquals("every contract key is defined in $xml", contract.keys, ide.keys)
        for ((key, binding) in contract) {
            val (role, italic, underline) = binding
            val attributes = ide.getValue(key)
            assertEquals("$key in $xml", vscodeColor(vscode, role.first, role.second), attributes["FOREGROUND"]?.uppercase())
            assertEquals("$key italic in $xml", italic, attributes["FONT_TYPE"] == "2")
            assertEquals("$key underline in $xml", underline, attributes["EFFECT_TYPE"] == "1")
        }
        assertTrue(ide.isNotEmpty())
    }

    @Test
    fun test_dark_scheme_equals_the_vscode_dark_theme() = check("axle-dark-color-theme.json", "AxleDark.xml")

    @Test
    fun test_light_scheme_equals_the_vscode_light_theme() = check("axle-light-color-theme.json", "AxleLight.xml")
}
