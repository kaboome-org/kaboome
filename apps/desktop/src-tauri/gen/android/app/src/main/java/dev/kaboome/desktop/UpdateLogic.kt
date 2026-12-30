package dev.kaboome.desktop

import android.content.pm.PackageInstaller

/**
 * What UpdatePlugin decides, without Android's services: kept apart so it can
 * be tested on the JVM (`src/test`). The codes are read by updates.rs.
 */
object UpdateLogic {
  /** An app, installed or as a file. `signers`: SHA-256 of its signing certificates. */
  data class Apk(val name: String, val code: Long, val version: String?, val signers: Set<String>)

  /**
   * Why `file` must not replace `installed`, or null if it may. `offered` is the
   * release's version, which updates.rs found to be newer (SemVer). The version
   * code only rises (build-config.mjs), so a file with a lower one is not that release.
   */
  fun refusal(installed: Apk, file: Apk?, offered: String): String? = when {
    file == null || file.name != installed.name -> "package"
    // Unsigned or unreadable never counts as the same.
    file.signers.isEmpty() || file.signers != installed.signers -> "signature"
    file.version != offered || file.code < installed.code -> "package"
    else -> null
  }

  /** How long Android may stay silent while Kaboome is in front again after the question. */
  const val SILENCE_MS = 30_000L

  /** Installer results (PackageManager) that mean: a protection or the device's owner said no, not the user. */
  private val BLOCKED = listOf("INSTALL_FAILED_VERIFICATION_FAILURE", "INSTALL_FAILED_VERIFICATION_TIMEOUT", "INSTALL_FAILED_USER_RESTRICTED")

  /**
   * The code for a final status of PackageInstaller; null for success. Android reports a
   * block by Play Protect as "aborted", like a "no" of the user: only the message, which
   * starts with the name of the result, tells them apart.
   */
  fun failure(status: Int, message: String?): String? = when {
    status == PackageInstaller.STATUS_SUCCESS -> null
    BLOCKED.any { message?.startsWith(it) == true } -> "blocked"
    // The general failure: with a name it is a technical error to be shown, without one help with the usual reason.
    status == PackageInstaller.STATUS_FAILURE -> if (message?.startsWith("INSTALL_") == true) "failed" else "blocked"
    else -> code(status)
  }

  private fun code(status: Int): String = when (status) {
    PackageInstaller.STATUS_FAILURE_ABORTED -> "cancelled"
    PackageInstaller.STATUS_FAILURE_BLOCKED -> "blocked"
    // What Android reports for another signature.
    PackageInstaller.STATUS_FAILURE_CONFLICT -> "signature"
    PackageInstaller.STATUS_FAILURE_STORAGE -> "storage"
    else -> "failed"
  }
}
