package dev.kaboome.desktop

import android.content.pm.PackageInstaller
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class UpdateLogicTest {
  private val installed = UpdateLogic.Apk("dev.kaboome.desktop", 1000, "0.1.0", setOf("aa"))
  private val update = installed.copy(code = 2000, version = "0.2.0")

  private fun refusal(from: UpdateLogic.Apk, file: UpdateLogic.Apk?) = UpdateLogic.refusal(from, file, "0.2.0")

  @Test
  fun a_newer_version_with_the_same_certificate_may_install() {
    assertNull(refusal(installed, update))
  }

  @Test
  fun another_certificate_is_refused() {
    assertEquals("signature", refusal(installed, update.copy(signers = setOf("bb"))))
    assertEquals("signature", refusal(installed, update.copy(signers = setOf("aa", "bb"))))
  }

  @Test
  fun a_missing_certificate_is_refused_even_if_ours_is_unreadable_too() {
    assertEquals("signature", refusal(installed, update.copy(signers = emptySet())))
    assertEquals("signature", refusal(installed.copy(signers = emptySet()), update.copy(signers = emptySet())))
  }

  @Test
  fun other_apps_old_versions_and_broken_files_are_refused() {
    assertEquals("package", refusal(installed, update.copy(name = "org.example.other")))
    assertEquals("package", refusal(installed, update.copy(version = "0.1.0")))
    assertEquals("package", refusal(installed, update.copy(code = 999)))
    assertEquals("package", refusal(installed, null))
  }

  @Test
  fun a_release_replaces_its_release_candidate() {
    // Both have the same version code.
    assertNull(refusal(installed.copy(code = 2000, version = "0.2.0-rc.1"), update))
  }

  @Test
  fun results_of_the_installer_have_a_code() {
    val code = { status: Int -> UpdateLogic.failure(status, null) }
    assertNull(code(PackageInstaller.STATUS_SUCCESS))
    assertEquals("cancelled", code(PackageInstaller.STATUS_FAILURE_ABORTED))
    assertEquals("signature", code(PackageInstaller.STATUS_FAILURE_CONFLICT))
    assertEquals("blocked", code(PackageInstaller.STATUS_FAILURE_BLOCKED))
    assertEquals("blocked", code(PackageInstaller.STATUS_FAILURE))
    assertEquals("storage", code(PackageInstaller.STATUS_FAILURE_STORAGE))
    assertEquals("failed", code(PackageInstaller.STATUS_FAILURE_INVALID))
  }

  @Test
  fun a_technical_error_is_not_taken_for_a_block() {
    // All of these are STATUS_FAILURE in Android 14.
    for (name in listOf("INSTALL_FAILED_INTERNAL_ERROR", "INSTALL_FAILED_SESSION_INVALID", "INSTALL_FAILED_WRONG_INSTALLED_VERSION")) {
      assertEquals("failed", UpdateLogic.failure(PackageInstaller.STATUS_FAILURE, "$name: details"))
    }
    assertEquals("blocked", UpdateLogic.failure(PackageInstaller.STATUS_FAILURE, ""))
  }

  @Test
  fun a_block_by_play_protect_is_not_taken_for_a_no_of_the_user() {
    // Statuses and names as PackageManager.installStatusToPublicStatus and installStatusToString give them (Android 14).
    val aborted = { message: String -> UpdateLogic.failure(PackageInstaller.STATUS_FAILURE_ABORTED, message) }
    assertEquals("blocked", aborted("INSTALL_FAILED_VERIFICATION_FAILURE: Install not allowed"))
    assertEquals("blocked", aborted("INSTALL_FAILED_VERIFICATION_TIMEOUT"))
    assertEquals("cancelled", aborted("INSTALL_FAILED_ABORTED: User rejected permissions"))
    assertEquals("blocked", UpdateLogic.failure(PackageInstaller.STATUS_FAILURE_INCOMPATIBLE, "INSTALL_FAILED_USER_RESTRICTED: no"))
    assertNull(UpdateLogic.failure(PackageInstaller.STATUS_SUCCESS, "INSTALL_SUCCEEDED"))
  }
}
