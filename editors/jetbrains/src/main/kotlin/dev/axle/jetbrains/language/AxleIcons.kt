package dev.axle.jetbrains.language

import com.intellij.openapi.util.IconLoader
import javax.swing.Icon

/** The icons the plugin shows; one asset serves the file type, the run configurations and the wizard. */
object AxleIcons {
    @JvmField
    val FILE: Icon = IconLoader.getIcon("/icons/axle.svg", AxleIcons::class.java)
}
