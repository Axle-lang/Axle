package dev.axle.jetbrains.run

import com.intellij.execution.actions.ConfigurationContext
import com.intellij.execution.actions.LazyRunConfigurationProducer
import com.intellij.execution.configurations.ConfigurationFactory
import com.intellij.execution.configurations.ConfigurationTypeUtil
import com.intellij.openapi.util.Ref
import com.intellij.psi.PsiElement
import dev.axle.jetbrains.language.AxleFileType

/** Offers "Run" on a `.axle` file or an `axle.toml`: runs the file, or the project for a manifest. */
class AxleRunConfigurationProducer : LazyRunConfigurationProducer<AxleRunConfiguration>() {
    override fun getConfigurationFactory(): ConfigurationFactory =
        ConfigurationTypeUtil.findConfigurationType(AxleConfigurationType::class.java).configurationFactories[0]

    override fun setupConfigurationFromContext(
        configuration: AxleRunConfiguration,
        context: ConfigurationContext,
        sourceElement: Ref<PsiElement>,
    ): Boolean {
        val file = context.psiLocation?.containingFile?.virtualFile ?: return false
        val isManifest = file.name == MANIFEST
        if (!isManifest && file.fileType != AxleFileType) return false
        configuration.stored.subcommand = AxleSubcommand.RUN.word
        configuration.stored.target = if (isManifest) file.parent.path else file.path
        configuration.name = "axle run ${file.parent.name}/${file.name}".removeSuffix("/$MANIFEST")
        return true
    }

    override fun isConfigurationFromContext(
        configuration: AxleRunConfiguration,
        context: ConfigurationContext,
    ): Boolean {
        val file = context.psiLocation?.containingFile?.virtualFile ?: return false
        val expected = if (file.name == MANIFEST) file.parent.path else file.path
        return configuration.stored.target == expected && configuration.subcommand == AxleSubcommand.RUN
    }

    private companion object {
        const val MANIFEST = "axle.toml"
    }
}
