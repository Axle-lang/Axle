package dev.axle.jetbrains.lsp

import com.intellij.execution.configurations.GeneralCommandLine
import com.intellij.codeInsight.completion.CompletionResultSet
import com.intellij.codeInsight.lookup.LookupElement
import com.intellij.openapi.editor.colors.TextAttributesKey
import com.intellij.openapi.project.Project
import com.intellij.psi.PsiFile
import com.redhat.devtools.lsp4ij.LanguageServerFactory
import com.redhat.devtools.lsp4ij.client.features.LSPClientFeatures
import com.redhat.devtools.lsp4ij.client.features.LSPCodeLensFeature
import com.redhat.devtools.lsp4ij.client.features.LSPCompletionFeature
import com.redhat.devtools.lsp4ij.client.features.LSPInlayHintFeature
import com.redhat.devtools.lsp4ij.client.features.LSPSemanticTokensFeature
import com.redhat.devtools.lsp4ij.features.completion.CompletionPrefix
import com.redhat.devtools.lsp4ij.server.OSProcessStreamConnectionProvider
import com.redhat.devtools.lsp4ij.server.StreamConnectionProvider
import dev.axle.jetbrains.settings.AxleSettings
import org.eclipse.lsp4j.CompletionItem
import org.eclipse.lsp4j.CompletionItemKind

/** Starts `axle-lsp` over stdio for every project that holds `.axle` files. */
class AxleLanguageServerFactory : LanguageServerFactory {
    override fun createConnectionProvider(project: Project): StreamConnectionProvider =
        AxleConnectionProvider(project)

    override fun createClientFeatures(): LSPClientFeatures =
        LSPClientFeatures()
            .setSemanticTokensFeature(AxleSemanticTokens())
            .setInlayHintFeature(AxleInlayHints())
            .setCodeLensFeature(AxleCodeLens())
            .setCompletionFeature(AxleCompletion())
}

/** Builds the server command line from the settings: explicit path, project build output, then `PATH`. */
class AxleConnectionProvider(project: Project) : OSProcessStreamConnectionProvider() {
    init {
        val settings = AxleSettings.get()
        val root = project.basePath
        val command = GeneralCommandLine(AxleServerLocator.server(settings.serverPath, root))
            .withParameters(lines(settings.serverArguments))
            .withEnvironment(environment(settings.serverEnvironment))
        if (root != null) command.withWorkDirectory(root)
        commandLine = command
    }

    private fun lines(text: String) = text.lines().map { it.trim() }.filter { it.isNotEmpty() }

    private fun environment(text: String): Map<String, String> =
        lines(text).mapNotNull { line ->
            val at = line.indexOf('=')
            if (at > 0) line.substring(0, at).trim() to line.substring(at + 1).trim() else null
        }.toMap()
}

/** Colours semantic tokens with [AxleSemanticColors]. */
class AxleSemanticTokens : LSPSemanticTokensFeature() {
    override fun getTextAttributesKey(
        tokenType: String,
        tokenModifiers: MutableList<String>,
        file: PsiFile,
    ): TextAttributesKey? = AxleSemanticColors.of(tokenType, tokenModifiers)
}

/** Honours the inlay-hint switches the server cannot see. */
class AxleInlayHints : LSPInlayHintFeature() {
    override fun isEnabled(file: PsiFile): Boolean = AxleSettings.get().inlayHintsEnabled
}

/** Honours the code-lens switch. */
class AxleCodeLens : LSPCodeLensFeature() {
    override fun isEnabled(file: PsiFile): Boolean = AxleSettings.get().codeLensEnabled
}

/** Drops snippet proposals when the user turned them off; the server offers them in bare-identifier position. */
class AxleCompletion : LSPCompletionFeature() {
    override fun addLookupItem(
        context: LSPCompletionContext,
        prefix: CompletionPrefix,
        resultSet: CompletionResultSet,
        lookupElement: LookupElement,
        priority: Int,
        item: CompletionItem,
    ) {
        if (item.kind == CompletionItemKind.Snippet && !AxleSettings.get().completionSnippetsEnabled) return
        super.addLookupItem(context, prefix, resultSet, lookupElement, priority, item)
    }
}
