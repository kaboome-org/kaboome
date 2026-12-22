package dev.kaboome.desktop

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin

@InvokeArg
class MeetingArgs {
    lateinit var url: String
    lateinit var packages: List<String>
}

@TauriPlugin
class MeetingPlugin(private val activity: Activity) : Plugin(activity) {
    @Command
    fun join(invoke: Invoke) {
        // Only Rust supplies package names. Try the original HTTPS URI intact,
        // including opaque Teams context and Zoom passcodes.
        val args = invoke.parseArgs(MeetingArgs::class.java)
        for (name in args.packages) {
            try {
                activity.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(args.url)).setPackage(name))
                invoke.resolve()
                return
            } catch (_: ActivityNotFoundException) {
                // Missing app or an unsupported link format.
            } catch (_: SecurityException) {
                // A managed profile may prevent launching the app.
            }
        }
        invoke.reject("No compatible meeting app")
    }
}
