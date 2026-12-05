package dev.axle.jetbrains.language

import com.intellij.openapi.fileTypes.LanguageFileType
import javax.swing.Icon

/** `.axle` source files. */
object AxleFileType : LanguageFileType(AxleLanguage) {
    const val EXTENSION = "axle"

    override fun getName(): String = "Axle"

    override fun getDescription(): String = "Axle source file"

    override fun getDefaultExtension(): String = EXTENSION

    override fun getIcon(): Icon = AxleIcons.FILE
}
