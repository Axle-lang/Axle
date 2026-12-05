package dev.axle.jetbrains.language

import com.intellij.lang.Language

/** The Axle language: its id is what the language server mapping and the colour settings key on. */
object AxleLanguage : Language("Axle") {
    private fun readResolve(): Any = AxleLanguage

    override fun getDisplayName(): String = "Axle"

    override fun isCaseSensitive(): Boolean = true
}
