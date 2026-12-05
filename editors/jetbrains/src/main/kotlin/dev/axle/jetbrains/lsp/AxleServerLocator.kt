package dev.axle.jetbrains.lsp

import java.io.File

/** Where `axle-lsp` and its sibling `axle` come from, in the order the VS Code extension uses. */
object AxleServerLocator {
    private val windows = System.getProperty("os.name").lowercase().contains("win")
    private val serverFile = if (windows) "axle-lsp.exe" else "axle-lsp"
    private val compilerFile = if (windows) "axle.exe" else "axle"

    /** An explicit path wins; then `<project>/target/release|debug`; then the bare name on `PATH`. */
    fun server(configured: String, projectRoot: String?): String =
        resolve(configured, projectRoot, serverFile)

    /** `axle` is the sibling of the server binary when the server is a path, else it is found on `PATH`. */
    fun compiler(configured: String, projectRoot: String?): String {
        val server = server(configured, projectRoot)
        val sibling = File(server).parentFile?.resolve(compilerFile)
        return if (sibling != null && sibling.isFile) sibling.path else compilerFile
    }

    private fun resolve(configured: String, projectRoot: String?, file: String): String {
        val explicit = configured.trim()
        if (explicit.isNotEmpty()) return expand(explicit, projectRoot)
        if (projectRoot != null) {
            for (profile in listOf("release", "debug")) {
                val candidate = File(projectRoot, "target/$profile/$file")
                if (candidate.isFile) return candidate.path
            }
        }
        return file
    }

    private fun expand(path: String, projectRoot: String?): String {
        var out = path
        if (out.startsWith("~")) out = System.getProperty("user.home") + out.substring(1)
        if (projectRoot != null) out = out.replace("\${workspaceFolder}", projectRoot)
        val file = File(out)
        return if (!file.isAbsolute && projectRoot != null && out.contains(File.separatorChar)) {
            File(projectRoot, out).path
        } else {
            out
        }
    }
}
