package dev.axle.jetbrains.lexer

import com.intellij.lexer.LexerBase
import com.intellij.psi.TokenType
import com.intellij.psi.tree.IElementType

/**
 * Hand-written fallback lexer: classifies the text well enough to colour it before (or without) the
 * language server. Its only state is "inside a block comment", so incremental re-lexing restarts cleanly
 * at any line.
 */
class AxleLexer : LexerBase() {
    private var buffer: CharSequence = ""
    private var endOffset = 0
    private var tokenStart = 0
    private var tokenEnd = 0
    private var tokenType: IElementType? = null
    private var state = STATE_CODE

    override fun start(buffer: CharSequence, startOffset: Int, endOffset: Int, initialState: Int) {
        this.buffer = buffer
        this.endOffset = endOffset
        this.tokenEnd = startOffset
        this.state = initialState
        advance()
    }

    override fun getState(): Int = state

    override fun getTokenType(): IElementType? = tokenType

    override fun getTokenStart(): Int = tokenStart

    override fun getTokenEnd(): Int = tokenEnd

    override fun getBufferSequence(): CharSequence = buffer

    override fun getBufferEnd(): Int = endOffset

    override fun advance() {
        tokenStart = tokenEnd
        if (tokenStart >= endOffset) {
            tokenType = null
            return
        }
        if (state == STATE_BLOCK_COMMENT) {
            lexBlockCommentBody(tokenStart)
            return
        }
        val c = buffer[tokenStart]
        when {
            c.isWhitespace() -> lexWhitespace()
            c == '/' && peek(1) == '/' -> lexLineComment()
            c == '/' && peek(1) == '*' -> lexBlockCommentStart()
            c == '"' -> lexString()
            c == '\'' -> lexChar()
            c.isDigit() -> lexNumber()
            c == '@' && isIdentifierStart(peek(1)) -> lexAnnotation()
            isIdentifierStart(c) -> lexWord()
            else -> lexPunctuation(c)
        }
    }

    private fun peek(ahead: Int): Char {
        val at = tokenStart + ahead
        return if (at < endOffset) buffer[at] else '\u0000'
    }

    private fun finish(type: IElementType, end: Int) {
        tokenType = type
        tokenEnd = end
    }

    private fun lexWhitespace() {
        var end = tokenStart
        while (end < endOffset && buffer[end].isWhitespace()) end++
        finish(TokenType.WHITE_SPACE, end)
    }

    private fun lexLineComment() {
        var end = tokenStart
        while (end < endOffset && buffer[end] != '\n') end++
        val isDoc = peek(2) == '/' && peek(3) != '/'
        finish(if (isDoc) AxleTokenTypes.DOC_COMMENT else AxleTokenTypes.LINE_COMMENT, end)
    }

    private fun lexBlockCommentStart() {
        state = STATE_BLOCK_COMMENT
        lexBlockCommentBody(tokenStart + 2)
    }

    /** Scans to the closing `*` `/` (leaving the state) or to the end of the buffer (keeping it). */
    private fun lexBlockCommentBody(from: Int) {
        var end = from
        var closed = false
        while (end < endOffset) {
            if (buffer[end] == '*' && end + 1 < endOffset && buffer[end + 1] == '/') {
                end += 2
                closed = true
                break
            }
            end++
        }
        if (closed) state = STATE_CODE
        val isDoc = tokenStart + 2 < endOffset && buffer.startsWith("/**", tokenStart) &&
            !buffer.startsWith("/**/", tokenStart)
        finish(if (isDoc) AxleTokenTypes.DOC_COMMENT else AxleTokenTypes.BLOCK_COMMENT, end)
    }

    /** A string ends at its closing quote or at the end of the line; a backslash protects the next char. */
    private fun lexString() {
        var end = tokenStart + 1
        while (end < endOffset) {
            val c = buffer[end]
            if (c == '\\' && end + 1 < endOffset && buffer[end + 1] != '\n') {
                end += 2
                continue
            }
            if (c == '\n') break
            end++
            if (c == '"') break
        }
        finish(AxleTokenTypes.STRING, end)
    }

    private fun lexChar() {
        var end = tokenStart + 1
        while (end < endOffset) {
            val c = buffer[end]
            if (c == '\\' && end + 1 < endOffset && buffer[end + 1] != '\n') {
                end += 2
                continue
            }
            if (c == '\n') break
            end++
            if (c == '\'') break
        }
        finish(AxleTokenTypes.CHAR, end)
    }

    private fun lexNumber() {
        var end = tokenStart
        val radixed = peek(0) == '0' && peek(1) in RADIX_MARKERS
        if (radixed) end += 2
        while (end < endOffset) {
            val c = buffer[end]
            val takes = c.isLetterOrDigit() || c == '_' ||
                (!radixed && c == '.' && end + 1 < endOffset && buffer[end + 1].isDigit()) ||
                (!radixed && (c == '+' || c == '-') && end > tokenStart && buffer[end - 1] in EXPONENT_MARKERS &&
                    !buffer.startsWith("0x", tokenStart))
            if (!takes) break
            end++
        }
        finish(AxleTokenTypes.NUMBER, end)
    }

    private fun lexAnnotation() {
        var end = tokenStart + 1
        while (end < endOffset && isIdentifierPart(buffer[end])) end++
        finish(AxleTokenTypes.ANNOTATION, end)
    }

    private fun lexWord() {
        var end = tokenStart
        while (end < endOffset && isIdentifierPart(buffer[end])) end++
        val word = buffer.subSequence(tokenStart, end).toString()
        val type = when (word) {
            in AxleKeywords.CONSTANTS -> AxleTokenTypes.CONSTANT
            in AxleKeywords.PRIMITIVE_TYPES -> AxleTokenTypes.PRIMITIVE_TYPE
            in AxleKeywords.OWNERSHIP -> AxleTokenTypes.OWNERSHIP
            in AxleKeywords.WORDS -> AxleTokenTypes.KEYWORD
            else -> when {
                isSimdTypeName(word) -> AxleTokenTypes.PRIMITIVE_TYPE
                follows("fn", end) || isCalled(end) -> AxleTokenTypes.FUNCTION_NAME
                else -> AxleTokenTypes.IDENTIFIER
            }
        }
        finish(type, end)
    }

    /** True when the word starting at [tokenStart] comes right after the keyword [word]. */
    private fun follows(word: String, wordEnd: Int): Boolean {
        var i = tokenStart - 1
        while (i >= 0 && buffer[i].isWhitespace()) i--
        val start = i - word.length + 1
        if (start < 0 || wordEnd < 0) return false
        if (buffer.subSequence(start, i + 1).toString() != word) return false
        return start == 0 || !isIdentifierPart(buffer[start - 1])
    }

    /** True when the next significant character after [wordEnd] opens an argument list. */
    private fun isCalled(wordEnd: Int): Boolean {
        var i = wordEnd
        while (i < endOffset && buffer[i].isWhitespace()) i++
        return i < endOffset && buffer[i] == '('
    }

    private fun lexPunctuation(c: Char) {
        val type = when (c) {
            '(' -> AxleTokenTypes.LPAREN
            ')' -> AxleTokenTypes.RPAREN
            '{' -> AxleTokenTypes.LBRACE
            '}' -> AxleTokenTypes.RBRACE
            '[' -> AxleTokenTypes.LBRACKET
            ']' -> AxleTokenTypes.RBRACKET
            ',' -> AxleTokenTypes.COMMA
            ';' -> AxleTokenTypes.SEMICOLON
            '.' -> AxleTokenTypes.DOT
            in OPERATOR_CHARS -> AxleTokenTypes.OPERATOR
            else -> TokenType.BAD_CHARACTER
        }
        finish(type, tokenStart + 1)
    }

    private fun isIdentifierStart(c: Char) = c == '_' || c in 'a'..'z' || c in 'A'..'Z'

    private fun isIdentifierPart(c: Char) = isIdentifierStart(c) || c in '0'..'9'

    /** SIMD sugar such as `i32x4`: a primitive spelling followed by `x` and a lane count. */
    private fun isSimdTypeName(word: String): Boolean {
        val x = word.indexOf('x')
        if (x <= 0 || x == word.length - 1) return false
        return word.substring(0, x) in AxleKeywords.PRIMITIVE_TYPES &&
            word.substring(x + 1).all { it in '0'..'9' }
    }

    private companion object {
        const val STATE_CODE = 0
        const val STATE_BLOCK_COMMENT = 1
        const val RADIX_MARKERS = "xXbBoO"
        const val EXPONENT_MARKERS = "eE"
        const val OPERATOR_CHARS = "+-*/%=<>!&|^~?:#$\\"
    }
}
