package dev.axle.jetbrains.lexer

import com.intellij.lexer.LexerBase
import com.intellij.psi.TokenType
import com.intellij.psi.tree.IElementType

/**
 * Hand-written fallback lexer: classifies the text well enough to colour it before (or without) the language
 * server, by the rules the server uses when the text alone settles the question.
 *
 * Its state says what is left open at the start of a token: a comment, a string, or the code of a `${…}`.
 * A name is classified from the characters around it, which the state does not need to carry.
 */
class AxleLexer : LexerBase() {
    private var buffer: CharSequence = ""
    private var endOffset = 0
    private var tokenStart = 0
    private var tokenEnd = 0
    private var tokenType: IElementType? = null

    /** What is open at the start of the token, which is where an editor restarts from. */
    private var stateAtStart = STATE_CODE

    /** What is open after the token. */
    private var state = STATE_CODE

    override fun start(buffer: CharSequence, startOffset: Int, endOffset: Int, initialState: Int) {
        this.buffer = buffer
        this.endOffset = endOffset
        this.tokenEnd = startOffset
        this.state = initialState
        advance()
    }

    override fun getState(): Int = stateAtStart

    override fun getTokenType(): IElementType? = tokenType

    override fun getTokenStart(): Int = tokenStart

    override fun getTokenEnd(): Int = tokenEnd

    override fun getBufferSequence(): CharSequence = buffer

    override fun getBufferEnd(): Int = endOffset

    override fun advance() {
        tokenStart = tokenEnd
        stateAtStart = state
        if (tokenStart >= endOffset) {
            tokenType = null
            return
        }
        when (state) {
            STATE_BLOCK_COMMENT -> lexBlockComment(tokenStart)
            STATE_BLOCK_DOC -> lexDoc(tokenStart, isBlock = true)
            STATE_LINE_DOC -> lexDoc(tokenStart, isBlock = false)
            STATE_STRING -> lexStringPiece(tokenStart, '"')
            STATE_TEMPLATE -> lexStringPiece(tokenStart, '`')
            else -> lexCode()
        }
    }

    private fun lexCode() {
        val c = buffer[tokenStart]
        when {
            c.isWhitespace() -> lexWhitespace()
            c == '/' && peek(1) == '/' -> lexLineComment()
            c == '/' && peek(1) == '*' -> lexBlockCommentStart()
            c == '"' || c == '`' -> lexStringStart(c)
            c == '\'' -> lexChar()
            c.isDigit() -> lexNumber()
            c == '@' && isIdentifierStart(peek(1)) -> lexAnnotation()
            isIdentifierStart(c) -> lexWord()
            c == '{' && state >= STATE_HOLE -> lexBraceInHole(AxleTokenTypes.LBRACE, state + HOLE_DEPTH_STEP)
            c == '}' && state >= STATE_HOLE + HOLE_DEPTH_STEP ->
                lexBraceInHole(AxleTokenTypes.RBRACE, state - HOLE_DEPTH_STEP)
            c == '}' && state >= STATE_HOLE -> lexHoleEnd()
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
        if (peek(2) == '/' && peek(3) != '/') {
            state = resumable(STATE_LINE_DOC)
            lexDoc(tokenStart + 3, isBlock = false)
            return
        }
        finish(AxleTokenTypes.LINE_COMMENT, endOfLine(tokenStart))
    }

    private fun endOfLine(from: Int): Int {
        var end = from
        while (end < endOffset && buffer[end] != '\n') end++
        return end
    }

    private fun lexBlockCommentStart() {
        val isDoc = peek(2) == '*' && peek(3) != '/'
        if (isDoc) {
            state = resumable(STATE_BLOCK_DOC)
            lexDoc(tokenStart + 3, isBlock = true)
        } else {
            state = resumable(STATE_BLOCK_COMMENT)
            lexBlockComment(tokenStart + 2)
        }
    }

    /**
     * The state to enter, unless the code of a string is open: it is taken whole then, because one state
     * cannot say both what is open and what to come back to.
     */
    private fun resumable(wanted: Int): Int = if (state >= STATE_HOLE) state else wanted

    private fun lexBlockComment(from: Int) {
        val close = indexOf("*/", from)
        if (close >= 0 && state == STATE_BLOCK_COMMENT) state = STATE_CODE
        finish(AxleTokenTypes.BLOCK_COMMENT, if (close < 0) endOffset else close + 2)
    }

    /** One piece of a documentation comment: a tag (`@param`), or the text up to the next one. */
    private fun lexDoc(from: Int, isBlock: Boolean) {
        val close = if (isBlock) indexOf("*/", from) else -1
        val end = when {
            !isBlock -> endOfLine(from)
            close < 0 -> endOffset
            else -> close + 2
        }
        if (state >= STATE_HOLE) {
            finish(AxleTokenTypes.DOC_COMMENT, end)
            return
        }
        if (from == tokenStart && isDocTag(from)) {
            finish(AxleTokenTypes.DOC_TAG, endOfWord(from + 1))
            return
        }
        val tag = (from until end).firstOrNull { isDocTag(it) }
        if (tag != null) {
            finish(AxleTokenTypes.DOC_COMMENT, tag)
            return
        }
        if (!isBlock || close >= 0) state = STATE_CODE
        // The line ended on a tag: what is left is the line break itself.
        if (end == tokenStart) return lexWhitespace()
        finish(AxleTokenTypes.DOC_COMMENT, end)
    }

    private fun isDocTag(at: Int): Boolean =
        buffer[at] == '@' && buffer.subSequence(at + 1, endOfWord(at + 1)).toString() in DOC_TAGS

    private fun indexOf(text: String, from: Int): Int {
        val at = buffer.indexOf(text, from)
        return if (at < 0 || at + text.length > endOffset) -1 else at
    }

    private fun lexStringStart(quote: Char) {
        if (state >= STATE_HOLE) {
            finish(AxleTokenTypes.STRING, endOfNestedString(quote))
            return
        }
        state = if (quote == '"') STATE_STRING else STATE_TEMPLATE
        lexStringPiece(tokenStart + 1, quote)
    }

    /**
     * The text of a string up to its closing quote or the next `${`. A `"` string ends with its line; a
     * backslash protects the next character.
     */
    private fun lexStringPiece(from: Int, quote: Char) {
        if (from == tokenStart && opensHole(from)) {
            state = STATE_HOLE + if (quote == '`') HOLE_IN_TEMPLATE else 0
            finish(AxleTokenTypes.HOLE_START, from + 2)
            return
        }
        var end = from
        while (end < endOffset && !opensHole(end)) {
            val c = buffer[end]
            val endsHere = c == quote || (c == '\n' && quote == '"')
            if (endsHere) {
                state = STATE_CODE
                val isQuote = c == quote
                finish(AxleTokenTypes.STRING, if (isQuote) end + 1 else end)
                // The line ended on a hole: what is left is the line break itself.
                if (tokenEnd == tokenStart) lexWhitespace()
                return
            }
            end += if (c == '\\' && end + 1 < endOffset && buffer[end + 1] != '\n') 2 else 1
        }
        finish(AxleTokenTypes.STRING, end)
    }

    private fun opensHole(at: Int): Boolean = buffer[at] == '$' && at + 1 < endOffset && buffer[at + 1] == '{'

    /** A string inside the code of another is one piece, its own holes included. */
    private fun endOfNestedString(quote: Char): Int {
        var end = tokenStart + 1
        while (end < endOffset) {
            val c = buffer[end]
            if (c == '\n') return end
            end += if (c == '\\' && end + 1 < endOffset && buffer[end + 1] != '\n') 2 else 1
            if (c == quote) return end
        }
        return endOffset
    }

    private fun lexBraceInHole(type: IElementType, next: Int) {
        state = next
        finish(type, tokenStart + 1)
    }

    private fun lexHoleEnd() {
        state = if ((state - STATE_HOLE) % HOLE_DEPTH_STEP == HOLE_IN_TEMPLATE) STATE_TEMPLATE else STATE_STRING
        finish(AxleTokenTypes.HOLE_END, tokenStart + 1)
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

    private fun lexAnnotation() = finish(AxleTokenTypes.ANNOTATION, endOfWord(tokenStart + 1))

    private fun endOfWord(from: Int): Int {
        var end = from
        while (end < endOffset && isIdentifierPart(buffer[end])) end++
        return end
    }

    private fun lexWord() {
        val end = endOfWord(tokenStart)
        val word = buffer.subSequence(tokenStart, end).toString()
        val type = when {
            word in AxleKeywords.PRIMITIVE_TYPES || isSimdTypeName(word) -> AxleTokenTypes.PRIMITIVE_TYPE
            word == AxleKeywords.UNSAFE -> AxleTokenTypes.UNSAFE
            word in AxleKeywords.WORDS -> AxleTokenTypes.KEYWORD
            word[0] in 'A'..'Z' -> capitalised(word, end)
            word in AxleKeywords.CONTEXTUAL && !follows(".") && opensAName(end) -> AxleTokenTypes.KEYWORD
            else -> lowerCase(end)
        }
        finish(type, end)
    }

    /** A capitalised name: a type, a constant, or a variant behind the name of its enum. */
    private fun capitalised(word: String, end: Int): IElementType = when {
        opensPath(end) -> AxleTokenTypes.TYPE_NAME
        word.length > 1 && word.none { it in 'a'..'z' } -> AxleTokenTypes.CONSTANT_NAME
        follows("::") && isCapitalised(wordBefore(tokenStart - 2)) -> AxleTokenTypes.CONSTANT_NAME
        else -> AxleTokenTypes.TYPE_NAME
    }

    /** Any other name: a module, a function, a field, or a binding when nothing says otherwise. */
    private fun lowerCase(end: Int): IElementType = when {
        opensPath(end) -> AxleTokenTypes.MODULE_NAME
        follows("(") && wordBefore(tokenStart - 1) == "pub" -> AxleTokenTypes.KEYWORD
        isCalled(end) || follows("::") || wordBefore(tokenStart) == "fn" -> AxleTokenTypes.FUNCTION_NAME
        follows(".") && !follows("..") -> AxleTokenTypes.FIELD_NAME
        else -> AxleTokenTypes.IDENTIFIER
    }

    private fun isCapitalised(word: String) = word.isNotEmpty() && word[0] in 'A'..'Z'

    /** True when a name follows after a blank, which no name written as a value allows. */
    private fun opensAName(wordEnd: Int): Boolean {
        var next = wordEnd
        while (next < endOffset && buffer[next] == ' ') next++
        return next > wordEnd && next < endOffset && isIdentifierStart(buffer[next])
    }

    private fun opensPath(wordEnd: Int) = buffer.startsWith("::", wordEnd)

    /** True when [symbol] is written right before the token. */
    private fun follows(symbol: String): Boolean =
        tokenStart >= symbol.length && buffer.startsWith(symbol, tokenStart - symbol.length)

    /** The word that ends before [at], blanks skipped; empty when there is none. */
    private fun wordBefore(at: Int): String {
        var end = at
        while (end > 0 && buffer[end - 1].isWhitespace()) end--
        var start = end
        while (start > 0 && isIdentifierPart(buffer[start - 1])) start--
        return buffer.subSequence(start, end).toString()
    }

    /** True when an argument list follows, after the type arguments when there are some. */
    private fun isCalled(wordEnd: Int): Boolean {
        var i = wordEnd
        while (i < endOffset && buffer[i] == ' ') i++
        if (i < endOffset && buffer[i] == '<') {
            while (i < endOffset && (isIdentifierPart(buffer[i]) || buffer[i] in TYPE_ARGUMENT_CHARS)) i++
            if (buffer[i - 1] != '>') return false
        }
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
        const val STATE_BLOCK_DOC = 2
        const val STATE_LINE_DOC = 3
        const val STATE_STRING = 4
        const val STATE_TEMPLATE = 5

        /**
         * The code of a `${…}`. The lowest bit of what is added says which string to come back to, the rest
         * how many braces the code has opened.
         */
        const val STATE_HOLE = 8
        const val HOLE_IN_TEMPLATE = 1
        const val HOLE_DEPTH_STEP = 2

        /** What a list of type arguments is written with, besides names. */
        const val TYPE_ARGUMENT_CHARS = "<>, []"
        val DOC_TAGS = setOf("param", "return", "returns", "throws", "deprecated", "since", "see", "example")
        const val RADIX_MARKERS = "xXbBoO"
        const val EXPONENT_MARKERS = "eE"
        const val OPERATOR_CHARS = "+-*/%=<>!&|^~?:#$\\"
    }
}
