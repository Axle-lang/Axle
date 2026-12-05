package dev.axle.jetbrains

import dev.axle.jetbrains.lexer.AxleKeywords
import dev.axle.jetbrains.run.AxleSubcommand
import org.junit.Assert.assertEquals
import org.junit.Test
import java.io.File

/** The plugin's two hand-kept tables are compared with the compiler sources they mirror. */
class AxleParityTest {
    private fun repoFile(path: String): File {
        var dir: File? = File("").absoluteFile
        while (dir != null) {
            val candidate = File(dir, path)
            if (candidate.isFile) return candidate
            dir = dir.parentFile
        }
        error("$path not found above ${File("").absolutePath}")
    }

    @Test
    fun test_keywords_match_the_compiler_list() {
        val source = repoFile("crates/1-frontend/axle_lexer/src/keywords.rs").readText()
        val body = source.substringAfter("pub const KEYWORDS: &[&str] = &[").substringBefore("];")
        val compiler = Regex("\"([A-Za-z0-9_]+)\"").findAll(body).map { it.groupValues[1] }.toSet()
        assertEquals(compiler, AxleKeywords.ALL)
    }

    @Test
    fun test_subcommands_match_the_cli_enum() {
        val source = repoFile("crates/6-tools/axle_cli/src/cli_args.rs").readText()
        val enumBody = source.substringAfter("enum Commands").substringBefore("\n}")
        val variants = Regex("(?m)^    ([A-Z][A-Za-z]+)\\s*[{,(]").findAll(enumBody)
            .map { it.groupValues[1].lowercase() }.toSet()
        assertEquals(variants, AxleSubcommand.entries.map { it.word }.toSet())
    }
}
