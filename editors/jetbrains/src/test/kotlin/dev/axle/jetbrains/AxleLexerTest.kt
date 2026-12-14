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
            listOf("ANNOTATION:@vectorize", "NUMBER:0xFF_u8", "NUMBER:1.5e-3", "STRING:\"a\\\"b\"", "CHAR:'\\0'", "CONSTANT:null"),
            lex("@vectorize 0xFF_u8 1.5e-3 \"a\\\"b\" '\\0' null"),
        )
    }

    @Test
    fun test_lex_operators_and_dots() {
        assertEquals(
            listOf("IDENTIFIER:a", "OPERATOR:?", "DOT:.", "IDENTIFIER:b", "DOT:.", "DOT:.", "IDENTIFIER:c"),
            lex("a?.b..c"),
        )
    }

    @Test
    fun test_lex_unterminated_string_ends_at_the_line() {
        assertEquals(listOf("STRING:\"abc", "KEYWORD:let"), lex("\"abc\nlet"))
    }
}
