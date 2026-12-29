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
    assertNull(UpdateLogic.failure(PackageInstaller.STATUS_SUCCESS))
    assertEquals("cancelled", UpdateLogic.failure(PackageInstaller.STATUS_FAILURE_ABORTED))
    assertEquals("signature", UpdateLogic.failure(PackageInstaller.STATUS_FAILURE_CONFLICT))
    assertEquals("blocked", UpdateLogic.failure(PackageInstaller.STATUS_FAILURE_BLOCKED))
    assertEquals("storage", UpdateLogic.failure(PackageInstaller.STATUS_FAILURE_STORAGE))
    assertEquals("failed", UpdateLogic.failure(PackageInstaller.STATUS_FAILURE))
    assertEquals("failed", UpdateLogic.failure(PackageInstaller.STATUS_FAILURE_INVALID))
  }
}
