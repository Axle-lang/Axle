package dev.axle.jetbrains.settings

import com.intellij.openapi.fileChooser.FileChooserDescriptorFactory
import com.intellij.openapi.options.BoundSearchableConfigurable
import com.intellij.openapi.ui.DialogPanel
import com.intellij.ui.dsl.builder.bindSelected
import com.intellij.ui.dsl.builder.bindText
import com.intellij.ui.dsl.builder.panel

/** Settings | Languages & Frameworks | Axle. Changes to the server settings apply at the next server start. */
class AxleConfigurable : BoundSearchableConfigurable("Axle", "dev.axle-lang.intellij.settings") {
    override fun createPanel(): DialogPanel {
        val state = AxleSettings.get()
        return panel {
            group("Language server") {
                row("Server path:") {
                    textFieldWithBrowseButton(
                        FileChooserDescriptorFactory.createSingleFileDescriptor().withTitle("axle-lsp"),
                        null,
                    ) { it.path }
                        .bindText(state::serverPath)
                        .comment("Empty: <project>/target/release|debug/axle-lsp, then PATH.")
                }
                row("Arguments (one per line):") {
                    textArea().applyToComponent { rows = 2 }.bindText(state::serverArguments)
                }
                row("Environment (NAME=value per line):") {
                    textArea().applyToComponent { rows = 2 }.bindText(state::serverEnvironment)
                }
            }
            group("Editor") {
                row { checkBox("Inlay hints").bindSelected(state::inlayHintsEnabled) }
                row { checkBox("Code lens (references, implementors)").bindSelected(state::codeLensEnabled) }
                row { checkBox("Snippet completions").bindSelected(state::completionSnippetsEnabled) }
            }
        }
    }
}
