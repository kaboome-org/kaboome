package dev.kaboome.desktop

import java.io.InputStream
import java.security.MessageDigest

/** What the assistant's model decides without Android, so that it can be tested. */
object AssistantLogic {
    /** Where the model is on its way to the device. */
    enum class Stage { ABSENT, DOWNLOADING, WAITING, VERIFYING, READY, FAILED }

    /** The runtime is built for 64 bit only, and the model needs room beside other apps. */
    fun supported(abis: List<String>, totalMemory: Long): Boolean =
        ("arm64-v8a" in abis || "x86_64" in abis) && totalMemory >= MIN_MEMORY

    /** Phones sold with 6 GB report a little less. */
    private const val MIN_MEMORY = 5_000_000_000L

    /** Enough space for the file and a reserve, so the phone does not run full. */
    fun fits(free: Long, size: Long): Boolean = free >= size + 500_000_000L

    fun sha256(input: InputStream, onBytes: (Long) -> Unit = {}): String {
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(1 shl 20)
        var total = 0L
        while (true) {
            val n = input.read(buffer)
            if (n < 0) break
            digest.update(buffer, 0, n)
            total += n
            onBytes(total)
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    /** The runtime reads every number as a floating point one; 240.0 minutes are 240. */
    fun plain(value: Any?): Any? = when (value) {
        is Double -> if (value % 1.0 == 0.0 && kotlin.math.abs(value) < 9e15) value.toLong() else value
        is Float -> plain(value.toDouble())
        is Map<*, *> -> value.entries.associate { (k, v) -> k.toString() to plain(v) }
        is Iterable<*> -> value.map { plain(it) }
        else -> value
    }
}
