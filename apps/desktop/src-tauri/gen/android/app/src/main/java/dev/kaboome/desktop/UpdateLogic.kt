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
   * code alone cannot tell: it is the same for 0.2.0-rc.1 and 0.2.0.
   */
  fun refusal(installed: Apk, file: Apk?, offered: String): String? = when {
    file == null || file.name != installed.name -> "package"
    // Unsigned or unreadable never counts as the same.
    file.signers.isEmpty() || file.signers != installed.signers -> "signature"
    file.version != offered || file.code < installed.code -> "package"
    else -> null
  }

  /** The code for a final status of PackageInstaller; null for success. */
  fun failure(status: Int): String? = when (status) {
    PackageInstaller.STATUS_SUCCESS -> null
    PackageInstaller.STATUS_FAILURE_ABORTED -> "cancelled"
    PackageInstaller.STATUS_FAILURE_BLOCKED -> "blocked"
    // What Android reports for another signature.
    PackageInstaller.STATUS_FAILURE_CONFLICT -> "signature"
    PackageInstaller.STATUS_FAILURE_STORAGE -> "storage"
    else -> "failed"
  }
}
