package dev.kaboome.desktop

import android.content.pm.PackageInstaller

/**
 * What UpdatePlugin decides, without Android's services: kept apart so it can
 * be tested on the JVM (`src/test`). The codes are read by updates.rs.
 */
object UpdateLogic {
  /** An app, installed or as a file. `signers`: SHA-256 of its signing certificates. */
  data class Apk(val name: String, val version: Long, val signers: Set<String>)

  /** Why `file` must not replace `installed`, or null if it may. */
  fun refusal(installed: Apk, file: Apk?): String? = when {
    file == null || file.name != installed.name -> "package"
    // Unsigned or unreadable never counts as the same.
    file.signers.isEmpty() || file.signers != installed.signers -> "signature"
    file.version <= installed.version -> "package"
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
