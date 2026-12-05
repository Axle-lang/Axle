package dev.axle.jetbrains.editing

import com.intellij.codeInsight.editorActions.enter.EnterHandlerDelegate
import com.intellij.codeInsight.editorActions.enter.EnterHandlerDelegateAdapter
import com.intellij.openapi.actionSystem.DataContext
import com.intellij.openapi.editor.Editor
import com.intellij.openapi.editor.actionSystem.EditorActionHandler
import com.intellij.openapi.util.Ref
import com.intellij.psi.PsiFile
import dev.axle.jetbrains.language.AxleFileType

/**
 * Pressing Enter inside a `///` doc comment starts the next line with `/// `, as the VS Code language
 * configuration does. Block-comment continuation is left to the platform.
 */
class AxleDocCommentEnter : EnterHandlerDelegateAdapter() {
    override fun postProcessEnter(file: PsiFile, editor: Editor, dataContext: DataContext): EnterHandlerDelegate.Result {
        if (file.fileType != AxleFileType) return EnterHandlerDelegate.Result.Continue
        val document = editor.document
        val line = document.getLineNumber(editor.caretModel.offset)
        if (line == 0) return EnterHandlerDelegate.Result.Continue
        val previous = document.charsSequence.subSequence(
            document.getLineStartOffset(line - 1),
            document.getLineEndOffset(line - 1),
        )
        if (!previous.trimStart().startsWith(DOC_PREFIX)) return EnterHandlerDelegate.Result.Continue
        val here = document.charsSequence.subSequence(document.getLineStartOffset(line), document.getLineEndOffset(line))
        if (here.isNotBlank()) return EnterHandlerDelegate.Result.Continue
        document.insertString(editor.caretModel.offset, "$DOC_PREFIX ")
        editor.caretModel.moveToOffset(editor.caretModel.offset + DOC_PREFIX.length + 1)
        return EnterHandlerDelegate.Result.Continue
    }

    private companion object {
        const val DOC_PREFIX = "///"
    }
}
