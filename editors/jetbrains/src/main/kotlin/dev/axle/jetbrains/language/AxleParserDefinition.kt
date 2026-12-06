package dev.axle.jetbrains.language

import com.intellij.extapi.psi.PsiFileBase
import com.intellij.lang.ASTNode
import com.intellij.lang.ParserDefinition
import com.intellij.lang.PsiBuilder
import com.intellij.lang.PsiParser
import com.intellij.lexer.Lexer
import com.intellij.openapi.fileTypes.FileType
import com.intellij.openapi.project.Project
import com.intellij.psi.FileViewProvider
import com.intellij.psi.PsiElement
import com.intellij.psi.PsiFile
import com.intellij.psi.TokenType
import com.intellij.psi.tree.IElementType
import com.intellij.psi.tree.IFileElementType
import com.intellij.psi.tree.TokenSet
import dev.axle.jetbrains.lexer.AxleLexer
import dev.axle.jetbrains.lexer.AxleTokenTypes

/** The file node: a flat sequence of one leaf per token, so each word is its own element. */
class AxleFile(viewProvider: FileViewProvider) : PsiFileBase(viewProvider, AxleLanguage) {
    override fun getFileType(): FileType = AxleFileType
}

/**
 * A flat PSI: no grammar, only tokens. The language server owns every semantic answer, but the platform
 * resolves a position (Ctrl+hover underline, word under the caret) against the PSI leaf there, so without
 * one leaf per token the whole file would be a single element and underline as one.
 */
class AxleParserDefinition : ParserDefinition {
    private val fileType = IFileElementType(AxleLanguage)

    override fun createLexer(project: Project?): Lexer = AxleLexer()

    override fun createParser(project: Project?): PsiParser = PsiParser { root: IElementType, builder: PsiBuilder ->
        val file = builder.mark()
        while (!builder.eof()) builder.advanceLexer()
        file.done(root)
        builder.treeBuilt
    }

    override fun getFileNodeType(): IFileElementType = fileType

    override fun getCommentTokens(): TokenSet = TokenSet.create(
        AxleTokenTypes.LINE_COMMENT,
        AxleTokenTypes.BLOCK_COMMENT,
        AxleTokenTypes.DOC_COMMENT,
    )

    override fun getWhitespaceTokens(): TokenSet = TokenSet.create(TokenType.WHITE_SPACE)

    override fun getStringLiteralElements(): TokenSet = TokenSet.create(AxleTokenTypes.STRING, AxleTokenTypes.CHAR)

    override fun createElement(node: ASTNode): PsiElement =
        throw UnsupportedOperationException("the flat Axle tree has no composite nodes")

    override fun createFile(viewProvider: FileViewProvider): PsiFile = AxleFile(viewProvider)
}
