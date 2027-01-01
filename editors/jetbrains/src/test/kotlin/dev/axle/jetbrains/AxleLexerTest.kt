package dev.axle.jetbrains

import com.intellij.psi.TokenType
import dev.axle.jetbrains.lexer.AxleLexer
import dev.axle.jetbrains.lexer.AxleTokenTypes
import org.junit.Assert.assertEquals
import org.junit.Test

class AxleLexerTest {
    /** `kind:text` for every non-blank token. */
    private fun lex(source: String): List<String> {
        val lexer = AxleLexer()
        lexer.start(source, 0, source.length, 0)
        val out = mutableListOf<String>()
        while (lexer.tokenType != null) {
            if (lexer.tokenType != TokenType.WHITE_SPACE) {
                out += "${lexer.tokenType}:${source.substring(lexer.tokenStart, lexer.tokenEnd)}"
            }
            lexer.advance()
        }
        return out
    }

    @Test
    fun test_lex_declaration_with_primitive_and_simd_types() {
        assertEquals(
            listOf("KEYWORD:fn", "FUNCTION_NAME:f", "LPAREN:(", "RPAREN:)", "OPERATOR::", "PRIMITIVE_TYPE:i32x4"),
            lex("fn f() : i32x4"),
        )
    }

    @Test
    fun test_lex_comments_doc_and_block() {
        assertEquals(
            listOf("LINE_COMMENT:// a", "DOC_COMMENT:/// b", "BLOCK_COMMENT:/* c */", "DOC_COMMENT:/** d */"),
            lex("// a\n/// b\n/* c */ /** d */"),
        )
    }

    @Test
    fun test_lex_block_comment_state_survives_a_line_break() {
        val lexer = AxleLexer()
        val text = "/* open\nstill */ let"
        lexer.start(text, 0, text.length, 0)
        assertEquals(AxleTokenTypes.BLOCK_COMMENT, lexer.tokenType)
        assertEquals("/* open\nstill */", text.substring(lexer.tokenStart, lexer.tokenEnd))
    }

    @Test
    fun test_lex_literals_and_annotation() {
        assertEquals(
            listOf("ANNOTATION:@vectorize", "NUMBER:0xFF_u8", "NUMBER:1.5e-3", "STRING:\"a\\\"b\"", "CHAR:'\\0'", "KEYWORD:null"),
            lex("@vectorize 0xFF_u8 1.5e-3 \"a\\\"b\" '\\0' null"),
        )
    }

    @Test
    fun test_lex_operators_and_dots() {
        assertEquals(
            listOf("IDENTIFIER:a", "OPERATOR:?", "DOT:.", "FIELD_NAME:b", "DOT:.", "DOT:.", "IDENTIFIER:c"),
            lex("a?.b..c"),
        )
    }

    /** One name keeps its kind wherever it stands in an expression. */
    @Test
    fun test_lex_a_local_is_an_identifier_on_both_sides() {
        assertEquals(listOf("v", "v", "v"), lex("v = v ^ (v >>> 16);").filter { it.startsWith("IDENTIFIER:") }.map { it.substringAfter(":") })
    }

    @Test
    fun test_lex_names_by_their_place() {
        assertEquals(
            listOf(
                "MODULE_NAME:shapes", "TYPE_NAME:Disc", "TYPE_NAME:Color", "CONSTANT_NAME:Red", "CONSTANT_NAME:LIMIT",
                "FIELD_NAME:level", "FUNCTION_NAME:fill", "FUNCTION_NAME:same", "PRIMITIVE_TYPE:void",
            ),
            lex("shapes::Disc Color::Red LIMIT .level .fill(same<i32>()) void")
                .filter { it.contains("_NAME:") || it.endsWith("void") },
        )
    }

    @Test
    fun test_lex_a_word_that_is_a_keyword_only_before_a_name() {
        assertEquals(
            listOf("KEYWORD:impl", "TYPE_NAME:Shape", "KEYWORD:copy", "IDENTIFIER:a", "FIELD_NAME:copy", "KEYWORD:pub", "LPAREN:(", "KEYWORD:file", "RPAREN:)"),
            lex("impl Shape copy a .copy pub(file)").filterNot { it.startsWith("DOT:") },
        )
    }

    @Test
    fun test_lex_the_code_of_a_string_as_code() {
        assertEquals(
            listOf("STRING:\"a ", "HOLE_START:\${", "IDENTIFIER:n", "HOLE_END:}", "STRING: b\"", "SEMICOLON:;"),
            lex("\"a \${n} b\";"),
        )
        assertEquals(
            listOf("STRING:`x", "HOLE_START:\${", "LBRACE:{", "STRING:\"}\"", "RBRACE:}", "HOLE_END:}", "STRING:\ny`"),
            lex("`x\${{\"}\"}}\ny`"),
        )
    }

    @Test
    fun test_lex_a_documentation_tag() {
        assertEquals(
            listOf("DOC_COMMENT:/// ", "DOC_TAG:@param", "DOC_COMMENT: n it", "IDENTIFIER:x"),
            lex("/// @param n it\nx"),
        )
    }

    /** An editor restarts on a token from the state the lexer gives for it. */
    @Test
    fun test_lex_restarts_on_every_token() {
        val text = "fn f() { let a = `x \${ g({1}) } y`; } /** @see b\n c */ /// @return\n\"\${e}"
        val whole = AxleLexer().apply { start(text, 0, text.length, 0) }
        while (whole.tokenType != null) {
            val resumed = AxleLexer().apply { start(text, whole.tokenStart, text.length, whole.state) }
            assertEquals("at ${whole.tokenStart}", whole.tokenType, resumed.tokenType)
            assertEquals(whole.tokenEnd, resumed.tokenEnd)
            whole.advance()
        }
        assertEquals(text.length, whole.tokenStart)
    }

    @Test
    fun test_lex_unterminated_string_ends_at_the_line() {
        assertEquals(listOf("STRING:\"abc", "KEYWORD:let"), lex("\"abc\nlet"))
    }
}
