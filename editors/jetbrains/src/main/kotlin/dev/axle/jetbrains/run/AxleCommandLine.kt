package dev.axle.jetbrains.run

import com.intellij.execution.configurations.GeneralCommandLine
import dev.axle.jetbrains.lsp.AxleServerLocator
import dev.axle.jetbrains.settings.AxleSettings

/** The `axle` subcommands the plugin runs; a test compares this table with the compiler's `Commands` enum. */
enum class AxleSubcommand(val word: String, val takesTarget: Boolean) {
    BUILD("build", true),
    RUN("run", true),
    CHECK("check", true),
    FMT("fmt", true),
    BENCH("bench", true),
    PROFILE("profile", true),
    NEW("new", false),
    PORTS("ports", true),
    TOOLCHAIN("toolchain", false),
}

/** Builds `axle <subcommand> [target] [arguments]` with the compiler found next to the configured server. */
object AxleCommandLine {
    fun of(
        subcommand: AxleSubcommand,
        target: String,
        arguments: String,
        projectRoot: String?,
    ): GeneralCommandLine {
        val compiler = AxleServerLocator.compiler(AxleSettings.get().serverPath, projectRoot)
        val line = GeneralCommandLine(compiler, subcommand.word)
        if (subcommand.takesTarget && target.isNotBlank()) line.addParameter(target)
        line.addParameters(arguments.split(Regex("\\s+")).filter { it.isNotEmpty() })
        if (projectRoot != null) line.withWorkDirectory(projectRoot)
        return line
    }
}
