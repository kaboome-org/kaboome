package dev.kaboome.desktop

import android.app.Activity
import android.app.ActivityManager
import android.app.DownloadManager
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import com.google.ai.edge.litertlm.Backend
import com.google.ai.edge.litertlm.Content
import com.google.ai.edge.litertlm.Contents
import com.google.ai.edge.litertlm.Conversation
import com.google.ai.edge.litertlm.ConversationConfig
import com.google.ai.edge.litertlm.Engine
import com.google.ai.edge.litertlm.EngineConfig
import com.google.ai.edge.litertlm.LogSeverity
import com.google.ai.edge.litertlm.Message
import com.google.ai.edge.litertlm.OpenApiTool
import com.google.ai.edge.litertlm.tool
import java.io.File
import java.util.concurrent.Executors
import org.json.JSONArray
import org.json.JSONObject

@InvokeArg
class ModelArgs {
    lateinit var name: String
    lateinit var url: String
    lateinit var sha256: String
    var bytes: Long = 0
    var metered: Boolean = false
}

@InvokeArg
class SendArgs {
    lateinit var model: ModelArgs

    /** What Rust sends, see `device::Send`, as JSON. */
    lateinit var request: String
}

/**
 * The assistant's model on the phone: downloads it when asked, checks it, runs it.
 * Everything it says goes back to Rust, which decides about tools; nothing here
 * knows the calendar. Contents never go into the log.
 */
@TauriPlugin
class AssistantPlugin(private val activity: Activity) : Plugin(activity) {
    /** Loading and answering take seconds: one after the other, never on the UI thread. */
    private val worker = Executors.newSingleThreadExecutor()
    private val checker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private val downloads get() = activity.getSystemService(Context.DOWNLOAD_SERVICE) as DownloadManager
    private val prefs get() = activity.getSharedPreferences("assistant", Context.MODE_PRIVATE)

    @Volatile private var verified = -1L

    // Only the worker changes these. `gate` keeps `stop` from reaching a conversation
    // that is being closed.
    private var engine: Engine? = null
    private var conversation: Conversation? = null
    private val gate = Any()

    /** Set by `stop` until the answer it was meant for has ended. */
    @Volatile private var stopping = false

    /** The user ended it, not the time limit: that says nothing about the GPU. */
    @Volatile private var byUser = false
    @Volatile private var removed = false

    private fun folder() = File(activity.getExternalFilesDir(null) ?: activity.filesDir, "models")

    /** The checked file. Its name holds the checksum, so a new model is a new file. */
    private fun ready(m: ModelArgs) = File(folder(), "${m.sha256.take(16)}.litertlm")

    private fun part(m: ModelArgs) = File(folder(), "${m.sha256.take(16)}.part")

    private fun isReady(m: ModelArgs) = ready(m).length() == m.bytes

    private fun supported(): Boolean {
        val memory = ActivityManager.MemoryInfo()
        (activity.getSystemService(Context.ACTIVITY_SERVICE) as ActivityManager).getMemoryInfo(memory)
        return AssistantLogic.supported(Build.SUPPORTED_ABIS.toList(), memory.totalMem)
    }

    private fun answer(invoke: Invoke, stage: AssistantLogic.Stage, done: Long = 0) = invoke.resolve(
        JSObject().apply {
            put("supported", supported())
            put("stage", stage.name.lowercase())
            put("done", done)
        },
    )

    @Command
    fun status(invoke: Invoke) {
        val m = invoke.parseArgs(ModelArgs::class.java)
        if (isReady(m)) return answer(invoke, AssistantLogic.Stage.READY, m.bytes)
        if (verified >= 0) return answer(invoke, AssistantLogic.Stage.VERIFYING, verified)
        val id = prefs.getLong("download", -1)
        if (id < 0) {
            val failed = prefs.getBoolean("failed", false)
            return answer(invoke, if (failed) AssistantLogic.Stage.FAILED else AssistantLogic.Stage.ABSENT)
        }
        downloads.query(DownloadManager.Query().setFilterById(id)).use { c ->
            if (!c.moveToFirst()) {
                // Removed by the user in the system's list.
                forget(false)
                return answer(invoke, AssistantLogic.Stage.ABSENT)
            }
            val done = c.getLong(c.getColumnIndexOrThrow(DownloadManager.COLUMN_BYTES_DOWNLOADED_SO_FAR))
            when (c.getInt(c.getColumnIndexOrThrow(DownloadManager.COLUMN_STATUS))) {
                DownloadManager.STATUS_SUCCESSFUL -> {
                    verify(m)
                    answer(invoke, AssistantLogic.Stage.VERIFYING)
                }
                DownloadManager.STATUS_FAILED -> {
                    forget(true)
                    answer(invoke, AssistantLogic.Stage.FAILED)
                }
                DownloadManager.STATUS_RUNNING -> answer(invoke, AssistantLogic.Stage.DOWNLOADING, done)
                // Waits for Wi-Fi, or for the server.
                else -> answer(invoke, AssistantLogic.Stage.WAITING, done)
            }
        }
    }

    /** Drops the download and what it left behind. */
    private fun forget(failed: Boolean) {
        val id = prefs.getLong("download", -1)
        prefs.edit().remove("download").putBoolean("failed", failed).apply()
        if (id >= 0) downloads.remove(id)
        folder().listFiles()?.filter { it.name.endsWith(".part") }?.forEach { it.delete() }
    }

    @Synchronized
    private fun verify(m: ModelArgs) {
        if (verified >= 0) return
        verified = 0
        removed = false
        checker.execute {
            var good = false
            try {
                val sum = part(m).inputStream().use { AssistantLogic.sha256(it) { n -> verified = n } }
                good = sum == m.sha256 && !removed && part(m).renameTo(ready(m))
            } catch (_: Exception) {
                // Treated like a wrong checksum: download again.
            }
            forget(!good && !removed)
            verified = -1
        }
    }

    @Command
    fun download(invoke: Invoke) {
        val m = invoke.parseArgs(ModelArgs::class.java)
        if (isReady(m) || prefs.contains("download") || verified >= 0) return invoke.resolve()
        folder().mkdirs()
        if (!supported()) return invoke.reject("unsupported")
        if (!AssistantLogic.fits(folder().usableSpace, m.bytes)) return invoke.reject("space")
        part(m).delete()
        try {
            val id = downloads.enqueue(
                DownloadManager.Request(Uri.parse(m.url))
                    .setTitle(m.name)
                    // Its own would name the phone's model and Android version.
                    .addRequestHeader("User-Agent", "Kaboome")
                    .setAllowedOverMetered(m.metered)
                    .setAllowedOverRoaming(false)
                    .setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE)
                    .setDestinationUri(Uri.fromFile(part(m))),
            )
            prefs.edit().putLong("download", id).remove("failed").apply()
            invoke.resolve()
        } catch (_: Exception) {
            invoke.reject("download")
        }
    }

    /** Stops the download, or deletes the model. */
    @Command
    fun remove(invoke: Invoke) {
        removed = true
        byUser = true
        cancel()
        forget(false)
        worker.execute {
            unload()
            folder().listFiles()?.forEach { it.delete() }
            invoke.resolve()
        }
    }

    /** Ends the answer under way. The model may still finish loading first. */
    @Command
    fun stop(invoke: Invoke) {
        byUser = true
        cancel()
        invoke.resolve()
    }

    private fun cancel() {
        stopping = true
        synchronized(gate) {
            try {
                conversation?.cancelProcess()
            } catch (_: Exception) {
                // Nothing is running.
            }
        }
    }

    @Command
    fun send(invoke: Invoke) {
        val args = invoke.parseArgs(SendArgs::class.java)
        main.removeCallbacks(idle)
        val limit = Runnable { cancel() }
        worker.execute {
            stopping = false
            byUser = false
            main.postDelayed(limit, LIMIT_MS)
            try {
                val request = JSONObject(args.request)
                val messages = request.getJSONArray("messages").let { a -> List(a.length()) { a.getJSONObject(it) } }
                val reply = if (request.has("system")) {
                    if (!isReady(args.model)) return@execute invoke.reject("absent")
                    val engine = load(args.model)
                    if (stopping) return@execute invoke.reject("stopped")
                    start(engine, request, messages)
                } else {
                    val c = conversation ?: return@execute invoke.reject("ended")
                    c.sendMessage(toolResults(messages))
                }
                if (stopping) {
                    unload()
                    return@execute invoke.reject("stopped")
                }
                // It answered, so the GPU works here.
                prefs.edit().remove("trying-gpu").apply()
                invoke.resolve(replyOf(reply))
            } catch (_: OutOfMemoryError) {
                unload()
                invoke.reject("memory")
            } catch (_: Exception) {
                unload()
                invoke.reject(if (stopping) "stopped" else "run")
            } catch (_: LinkageError) {
                // The native library is missing or does not fit this phone.
                unload()
                invoke.reject("run")
            } finally {
                // At the time limit the note stays: a GPU that hangs is not tried again.
                if (byUser) prefs.edit().remove("trying-gpu").apply()
                main.removeCallbacks(limit)
                // Two gigabytes are not kept longer than the conversation needs them.
                main.postDelayed(idle, IDLE_MS)
            }
        }
    }

    private val idle = Runnable { worker.execute { unload() } }

    private fun endConversation() = synchronized(gate) {
        conversation?.close()
        conversation = null
    }

    private fun unload() {
        endConversation()
        engine?.close()
        engine = null
    }

    private fun load(m: ModelArgs): Engine {
        engine?.let { return it }
        // Before Android 11 other apps with access to the storage can change the file.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            val sum = ready(m).inputStream().use { AssistantLogic.sha256(it) }
            if (sum != m.sha256) {
                ready(m).delete()
                error("checksum")
            }
        }
        Engine.setNativeMinLogSeverity(LogSeverity.ERROR)
        // A driver may take the whole app down instead of failing. The note is still
        // there after such a crash, and from then on the processor does the work.
        // The app may also just have been closed meanwhile, so every version tries again.
        if (prefs.getBoolean("trying-gpu", false)) noGpu()
        if (prefs.getInt("no-gpu-version", -1) != BuildConfig.VERSION_CODE) {
            prefs.edit().putBoolean("trying-gpu", true).commit()
            try {
                return open(m, Backend.GPU())
            } catch (_: Exception) {
                noGpu()
            }
        }
        return open(m, Backend.CPU())
    }

    private fun noGpu() {
        prefs.edit().remove("trying-gpu").putInt("no-gpu-version", BuildConfig.VERSION_CODE).commit()
    }

    private fun open(m: ModelArgs, backend: Backend): Engine {
        val cache = File(activity.cacheDir, "litertlm").apply { mkdirs() }
        val e = Engine(EngineConfig(ready(m).path, backend, maxNumTokens = MAX_TOKENS, cacheDir = cache.path))
        try {
            e.initialize()
        } catch (x: Exception) {
            e.close()
            throw x
        }
        engine = e
        return e
    }

    private fun start(engine: Engine, request: JSONObject, messages: List<JSONObject>): Message {
        endConversation()
        val definitions = request.getJSONArray("tools")
        val tools = List(definitions.length()) {
            val description = definitions.getJSONObject(it).getJSONObject("function").toString()
            tool(object : OpenApiTool {
                override fun getToolDescriptionJsonString() = description

                // Never called: the app runs the tools itself, see automaticToolCalling.
                override fun execute(paramsJsonString: String) = error("not here")
            })
        }
        val c = engine.createConversation(
            ConversationConfig(
                systemInstruction = Contents.of(request.getString("system")),
                initialMessages = messages.dropLast(1).map {
                    val text = it.getString("content")
                    if (it.getString("role") == "user") Message.user(text) else Message.model(text)
                },
                tools = tools,
                automaticToolCalling = false,
            ),
        )
        synchronized(gate) { conversation = c }
        return c.sendMessage(Message.user(messages.last().getString("content")))
    }

    private fun toolResults(messages: List<JSONObject>): Message =
        Message.tool(Contents.of(messages.map { Content.ToolResponse(it.getString("tool_name"), it.getString("content")) }))

    private fun replyOf(m: Message): JSObject {
        val calls = JSONArray()
        for (call in m.toolCalls) {
            calls.put(JSONObject().put("name", call.name).put("arguments", JSONObject.wrap(AssistantLogic.plain(call.arguments))))
        }
        val text = m.contents.contents.filterIsInstance<Content.Text>().joinToString("") { it.text }
        val reply = JSObject()
        reply.put("text", text)
        reply.put("calls", calls)
        return reply
    }

    private companion object {
        const val MAX_TOKENS = 8192
        const val IDLE_MS = 3 * 60 * 1000L

        /** For one answer of the model, as on the desktop. */
        const val LIMIT_MS = 10 * 60 * 1000L
    }
}
