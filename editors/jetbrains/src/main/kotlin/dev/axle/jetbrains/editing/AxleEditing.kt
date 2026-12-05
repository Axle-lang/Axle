package dev.axle.jetbrains.editing

import com.intellij.lang.BracePair
import com.intellij.lang.Commenter
import com.intellij.lang.PairedBraceMatcher
import com.intellij.psi.PsiFile
import com.intellij.psi.tree.IElementType
import dev.axle.jetbrains.lexer.AxleTokenTypes

/** `//` line comments and the block comment pair. */
class AxleCommenter : Commenter {
    override fun getLineCommentPrefix(): String = "//"

    override fun getBlockCommentPrefix(): String = "/*"

    override fun getBlockCommentSuffix(): String = "*/"

    override fun getCommentedBlockCommentPrefix(): String? = null

    override fun getCommentedBlockCommentSuffix(): String? = null
}

/** Matches `()`, `{}` and `[]`; the bracket tokens come from the fallback lexer. */
class AxleBraceMatcher : PairedBraceMatcher {
    override fun getPairs(): Array<BracePair> = PAIRS

    override fun isPairedBracesAllowedBeforeType(lbraceType: IElementType, contextType: IElementType?) = true

    override fun getCodeConstructStart(file: PsiFile?, openingBraceOffset: Int): Int = openingBraceOffset

    private companion object {
        val PAIRS = arrayOf(
            BracePair(AxleTokenTypes.LPAREN, AxleTokenTypes.RPAREN, false),
            BracePair(AxleTokenTypes.LBRACE, AxleTokenTypes.RBRACE, true),
            BracePair(AxleTokenTypes.LBRACKET, AxleTokenTypes.RBRACKET, false),
        )
    }
}
