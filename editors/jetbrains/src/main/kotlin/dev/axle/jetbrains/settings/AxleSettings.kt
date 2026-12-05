package dev.axle.jetbrains.settings

import com.intellij.openapi.application.ApplicationManager
import com.intellij.openapi.components.PersistentStateComponent
import com.intellij.openapi.components.Service
import com.intellij.openapi.components.State
import com.intellij.openapi.components.Storage

/** What the user chose; the server itself has no settings, so every switch is applied by the client. */
data class AxleSettingsState(
    /** Explicit `axle-lsp` path; empty means "look beside the project, then on PATH". */
    var serverPath: String = "",
    /** Extra arguments for the server, one per line. */
    var serverArguments: String = "",
    /** Extra environment for the server, one `NAME=value` per line. */
    var serverEnvironment: String = "",
    var inlayHintsEnabled: Boolean = true,
    var codeLensEnabled: Boolean = true,
    var completionSnippetsEnabled: Boolean = true,
)

/** Application-wide persistent settings. */
@Service(Service.Level.APP)
@State(name = "AxleSettings", storages = [Storage("axle.xml")])
class AxleSettings : PersistentStateComponent<AxleSettingsState> {
    private var current = AxleSettingsState()

    override fun getState(): AxleSettingsState = current

    override fun loadState(state: AxleSettingsState) {
        current = state
    }

    companion object {
        fun get(): AxleSettingsState =
            ApplicationManager.getApplication().getService(AxleSettings::class.java).state
    }
}
