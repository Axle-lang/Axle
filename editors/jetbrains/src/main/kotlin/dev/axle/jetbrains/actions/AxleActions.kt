package dev.axle.jetbrains.actions

import com.intellij.execution.process.CapturingProcessHandler
import com.intellij.notification.NotificationGroupManager
import com.intellij.notification.NotificationType
import com.intellij.openapi.actionSystem.AnAction
import com.intellij.openapi.actionSystem.AnActionEvent
import com.intellij.openapi.fileChooser.FileChooserDescriptorFactory
import com.intellij.openapi.progress.ProgressIndicator
import com.intellij.openapi.progress.ProgressManager
import com.intellij.openapi.progress.Task
import com.intellij.openapi.project.Project
import com.intellij.openapi.ui.Messages
import com.intellij.openapi.fileChooser.FileChooser
import com.intellij.openapi.project.ex.ProjectManagerEx
import dev.axle.jetbrains.run.AxleCommandLine
import dev.axle.jetbrains.run.AxleSubcommand
import java.nio.file.Path

private const val NOTIFICATION_GROUP = "Axle"

/** Runs one `axle` command off the UI thread and reports its output as a notification. */
internal fun runAxle(project: Project?, title: String, subcommand: AxleSubcommand, arguments: String, directory: String?, onSuccess: (() -> Unit)? = null) {
    ProgressManager.getInstance().run(object : Task.Backgroundable(project, title, true) {
        override fun run(indicator: ProgressIndicator) {
            val line = AxleCommandLine.of(subcommand, "", arguments, directory)
            val output = try {
                CapturingProcessHandler(line).runProcessWithProgressIndicator(indicator)
            } catch (failure: Exception) {
                notify(project, title, "Could not start axle: ${failure.message}", NotificationType.ERROR)
                return
            }
            val text = (output.stdout + output.stderr).trim().ifEmpty { "(no output)" }
            val kind = if (output.exitCode == 0) NotificationType.INFORMATION else NotificationType.ERROR
            notify(project, title, text, kind)
            if (output.exitCode == 0) onSuccess?.invoke()
        }
    })
}

private fun notify(project: Project?, title: String, text: String, kind: NotificationType) {
    NotificationGroupManager.getInstance().getNotificationGroup(NOTIFICATION_GROUP)
        .createNotification(title, text, kind)
        .notify(project)
}

/** Tools | Axle | Toolchain Status: `axle toolchain status`. */
class ToolchainStatusAction : AnAction("Axle: Toolchain Status") {
    override fun actionPerformed(event: AnActionEvent) {
        runAxle(event.project, "Axle toolchain", AxleSubcommand.TOOLCHAIN, "status", event.project?.basePath)
    }
}

/** Tools | Axle | Install Toolchain: `axle toolchain install --accept-license` (Windows system libraries). */
class ToolchainInstallAction : AnAction("Axle: Install Toolchain (accept license)") {
    override fun actionPerformed(event: AnActionEvent) {
        val agreed = Messages.showYesNoDialog(
            event.project,
            "Install the system libraries of the Axle toolchain? This accepts their license.",
            "Axle Toolchain",
            Messages.getQuestionIcon(),
        )
        if (agreed != Messages.YES) return
        runAxle(event.project, "Axle toolchain install", AxleSubcommand.TOOLCHAIN, "install --accept-license", event.project?.basePath)
    }
}

/** Tools | Axle | New Project: asks for a folder and a name, runs `axle new`, then opens the result. */
class NewProjectAction : AnAction("Axle: New Project…") {
    override fun actionPerformed(event: AnActionEvent) {
        val parent = FileChooser.chooseFile(
            FileChooserDescriptorFactory.createSingleFolderDescriptor().withTitle("Folder for the new Axle project"),
            event.project,
            null,
        ) ?: return
        val name = Messages.showInputDialog(
            event.project, "Project name:", "New Axle Project", null, "my_project", null,
        )?.trim()
        if (name.isNullOrEmpty()) return
        val library = Messages.showYesNoDialog(
            event.project, "Create a library instead of a program?", "New Axle Project", Messages.getQuestionIcon(),
        ) == Messages.YES
        val arguments = if (library) "$name --lib" else name
        runAxle(event.project, "axle new $name", AxleSubcommand.NEW, arguments, parent.path) {
            val created = Path.of(parent.path, name)
            ProjectManagerEx.getInstanceEx().openProject(created, com.intellij.ide.impl.OpenProjectTask.build())
        }
    }
}
