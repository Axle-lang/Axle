package dev.axle.jetbrains

import com.google.gson.JsonObject
import com.google.gson.JsonParser
import dev.axle.jetbrains.lexer.AxleSyntaxHighlighter
import dev.axle.jetbrains.lexer.AxleTokenTypes
import dev.axle.jetbrains.lsp.AxleSemanticColors
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

/**
 * `editors/palette.json` is the only place a colour is chosen. The schemes of this plugin and the themes of
 * the VS Code extension are written from it, and both ways of painting a file, the fallback lexer and the
 * semantic tokens, go through its roles.
 */
class AxleColorParityTest {
    private val palette = JsonParser.parseString(repoFile("editors/palette.json").readText()).asJsonObject
    private val roles = palette.getAsJsonArray("roles").map { it.asJsonObject }

    private fun repoFile(path: String): File {
        var dir: File? = File("").absoluteFile
        while (dir != null) {
            val candidate = File(dir, path)
            if (candidate.isFile) return candidate
            dir = dir.parentFile
        }
        error("$path not found")
    }

    private fun JsonObject.names(list: String) = getAsJsonArray(list).map { it.asString }

    private fun keyOf(role: JsonObject) = "AXLE_${role.get("name").asString.uppercase()}"

    private fun isItalic(role: JsonObject) = role.get("italic")?.asBoolean ?: false

    private fun assertTheme(mode: String) {
        val theme = JsonParser.parseString(repoFile("editors/vscode/themes/axle-$mode-color-theme.json").readText()).asJsonObject
        val semantic = theme.getAsJsonObject("semanticTokenColors")
        assertEquals(roles.flatMap { it.names("semantic") }.toSet(), semantic.keySet())
        val rules = theme.getAsJsonArray("tokenColors").map { it.asJsonObject }
        for (role in roles) {
            val color = role.get(mode).asString
            role.names("semantic").forEach {
                assertEquals("$it in $mode", color, semantic.getAsJsonObject(it).get("foreground").asString)
            }
            val rule = rules.single { it.names("scope") == role.names("scopes") }
            assertEquals(color, rule.getAsJsonObject("settings").get("foreground").asString)
        }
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

    private fun assertScheme(mode: String, xml: String) {
        val ide = scheme(repoFile("editors/jetbrains/src/main/resources/colorSchemes/$xml"))
        assertEquals("every role is in $xml", roles.map(::keyOf).toSet(), ide.keys)
        for (role in roles) {
            val attributes = ide.getValue(keyOf(role))
            assertEquals("${keyOf(role)} in $xml", role.get(mode).asString.removePrefix("#"), attributes["FOREGROUND"])
            assertEquals("${keyOf(role)} italic in $xml", isItalic(role), attributes["FONT_TYPE"] == "2")
            assertNull("nothing is underlined by default", attributes["EFFECT_TYPE"])
        }
    }

    @Test
    fun test_schemes_hold_the_palette() {
        assertScheme("dark", "AxleDark.xml")
        assertScheme("light", "AxleLight.xml")
    }

    @Test
    fun test_vscode_themes_hold_the_palette() {
        assertTheme("dark")
        assertTheme("light")
    }

    /** A selector of the palette (`variable.readonly`) and the key the server's token gets here agree. */
    @Test
    fun test_semantic_tokens_are_painted_with_the_key_of_their_role() {
        for (role in roles) {
            for (selector in role.names("semantic")) {
                val (kind, modifiers) = selector.split(".").let { it.first() to it.drop(1) }
                assertEquals(selector, keyOf(role), AxleSemanticColors.of(kind, modifiers)?.externalName)
            }
        }
    }

    /** Declaring, reading, writing or mutating a thing does not change what it is. */
    @Test
    fun test_a_modifier_of_use_changes_no_colour() {
        for (kind in listOf("variable", "parameter", "property", "function", "method", "class", "keyword")) {
            for (modifier in listOf("declaration", "definition", "mutable", "static", "abstract", "ownership", "controlFlow")) {
                assertEquals("$kind.$modifier", AxleSemanticColors.of(kind, emptyList()), AxleSemanticColors.of(kind, listOf(modifier)))
            }
        }
    }

    /** What the lexer says of a word of a fixed kind is what the server will say. */
    @Test
    fun test_the_fallback_lexer_paints_with_the_same_roles() {
        val highlighter = AxleSyntaxHighlighter()
        val same = mapOf(
            AxleTokenTypes.IDENTIFIER to "variable",
            AxleTokenTypes.FIELD_NAME to "property",
            AxleTokenTypes.CONSTANT_NAME to "enumMember",
            AxleTokenTypes.FUNCTION_NAME to "function",
            AxleTokenTypes.TYPE_NAME to "class",
            AxleTokenTypes.PRIMITIVE_TYPE to "builtinType",
            AxleTokenTypes.MODULE_NAME to "namespace",
            AxleTokenTypes.KEYWORD to "keyword",
            AxleTokenTypes.ANNOTATION to "decorator",
            AxleTokenTypes.STRING to "string",
            AxleTokenTypes.NUMBER to "number",
        )
        for ((lexed, semantic) in same) {
            assertEquals("$lexed", AxleSemanticColors.of(semantic, emptyList()), highlighter.getTokenHighlights(lexed).single())
        }
    }
}
