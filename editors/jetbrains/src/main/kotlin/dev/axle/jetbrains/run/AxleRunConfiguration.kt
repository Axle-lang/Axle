package dev.axle.jetbrains.run

import com.intellij.execution.Executor
import com.intellij.execution.configurations.ConfigurationFactory
import com.intellij.execution.configurations.ConfigurationType
import com.intellij.execution.configurations.RunConfiguration
import com.intellij.execution.configurations.RunConfigurationBase
import com.intellij.execution.configurations.RunConfigurationOptions
import com.intellij.execution.configurations.RunProfileState
import com.intellij.execution.configurations.CommandLineState
import com.intellij.execution.configurations.ConfigurationTypeBase
import com.intellij.execution.process.KillableColoredProcessHandler
import com.intellij.execution.process.ProcessHandler
import com.intellij.execution.runners.ExecutionEnvironment
import com.intellij.openapi.options.SettingsEditor
import com.intellij.openapi.project.Project
import com.intellij.ui.dsl.builder.bindText
import com.intellij.ui.dsl.builder.panel
import com.intellij.ui.dsl.builder.AlignX
import dev.axle.jetbrains.language.AxleIcons
import javax.swing.JComponent

/** What a run configuration stores. */
class AxleRunOptions : RunConfigurationOptions() {
    private val subcommandName = string(AxleSubcommand.RUN.word).provideDelegate(this, "subcommand")
    private val targetPath = string("").provideDelegate(this, "target")
    private val extraArguments = string("").provideDelegate(this, "arguments")

    var subcommand: String
        get() = subcommandName.getValue(this) ?: AxleSubcommand.RUN.word
        set(value) = subcommandName.setValue(this, value)

    var target: String
        get() = targetPath.getValue(this) ?: ""
        set(value) = targetPath.setValue(this, value)

    var arguments: String
        get() = extraArguments.getValue(this) ?: ""
        set(value) = extraArguments.setValue(this, value)
}

/** `axle <subcommand> <target> <arguments>` run from the project root. */
class AxleRunConfiguration(project: Project, factory: ConfigurationFactory, name: String) :
    RunConfigurationBase<AxleRunOptions>(project, factory, name) {

    override fun getOptions(): AxleRunOptions = super.getOptions() as AxleRunOptions

    /** The stored fields, readable from the editor and the producer. */
    val stored: AxleRunOptions
        get() = options

    val subcommand: AxleSubcommand
        get() = AxleSubcommand.entries.firstOrNull { it.word == options.subcommand } ?: AxleSubcommand.RUN

    override fun getConfigurationEditor(): SettingsEditor<out RunConfiguration> = AxleRunSettingsEditor()

    override fun getState(executor: Executor, environment: ExecutionEnvironment): RunProfileState =
        object : CommandLineState(environment) {
            override fun startProcess(): ProcessHandler {
                val line = AxleCommandLine.of(subcommand, options.target, options.arguments, project.basePath)
                return KillableColoredProcessHandler(line).also {
                    com.intellij.execution.process.ProcessTerminatedListener.attach(it)
                }
            }
        }
}

/** Edits the three fields of [AxleRunOptions]. */
class AxleRunSettingsEditor : SettingsEditor<AxleRunConfiguration>() {
    private var subcommand = AxleSubcommand.RUN.word
    private var target = ""
    private var arguments = ""
    private val form = panel {
        row("Subcommand:") {
            comboBox(AxleSubcommand.entries.map { it.word })
                .applyToComponent { selectedItem = subcommand }
                .onChanged { subcommand = it.selectedItem as String }
        }
        row("File or project:") {
            textField().align(AlignX.FILL).bindText(::target)
                .comment("A .axle file or a folder with axle.toml; empty runs on the project root.")
        }
        row("Arguments:") { textField().align(AlignX.FILL).bindText(::arguments) }
    }

    override fun resetEditorFrom(configuration: AxleRunConfiguration) {
        subcommand = configuration.stored.subcommand
        target = configuration.stored.target
        arguments = configuration.stored.arguments
        form.reset()
    }

    override fun applyEditorTo(configuration: AxleRunConfiguration) {
        form.apply()
        configuration.stored.subcommand = subcommand
        configuration.stored.target = target
        configuration.stored.arguments = arguments
    }

    override fun createEditor(): JComponent = form
}

/** The single configuration type; the subcommand is a field, not a type per command. */
class AxleConfigurationType : ConfigurationTypeBase(
    ID,
    "Axle",
    "Run an axle command (build, run, check, fmt, bench, profile)",
    AxleIcons.FILE,
) {
    init {
        addFactory(object : ConfigurationFactory(this) {
            override fun getId(): String = ID

            override fun createTemplateConfiguration(project: Project): RunConfiguration =
                AxleRunConfiguration(project, this, "Axle")

            override fun getOptionsClass(): Class<out RunConfigurationOptions> = AxleRunOptions::class.java
        })
    }

    companion object {
        const val ID = "AxleRunConfiguration"
    }
}
