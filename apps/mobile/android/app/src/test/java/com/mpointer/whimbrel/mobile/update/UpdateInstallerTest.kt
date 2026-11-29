package com.mpointer.whimbrel.mobile.update

import java.io.File
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class UpdateInstallerTest {
    @get:Rule val tmp = TemporaryFolder()

    private val update = AvailableUpdate(
        "0.9.86",
        "https://github.com/mpointer/whimbrel/releases/download/v0.9.86/Whimbrel-0.9.86.apk",
        "https://github.com/mpointer/whimbrel/releases/tag/v0.9.86",
    )

    private inner class Fake : UpdateInstaller.Platform {
        var allowed = true
        var downloadOk = true
        var expected = true
        var launchOk = true
        var downloads = 0
        var launches = 0
        var permissionOpens = 0
        val seen = mutableListOf<InstallState>()
        lateinit var installer: UpdateInstaller

        override fun canInstall() = allowed
        override fun openInstallPermission() { permissionOpens++ }
        override fun apkFile(version: String) = File(tmp.root, "Whimbrel-$version.apk")
        override suspend fun download(url: String, into: File, progress: (Float?) -> Unit): Boolean {
            downloads++
            progress(0.5f)
            seen += installer.state.value
            if (downloadOk) into.writeText("apk")
            return downloadOk
        }
        override fun isExpectedApk(file: File, version: String) = expected && file.isFile
        override fun launchInstaller(file: File): Boolean { launches++; return launchOk }
    }

    private fun setup(configure: Fake.() -> Unit = {}): Pair<Fake, UpdateInstaller> {
        val fake = Fake().apply(configure)
        val installer = UpdateInstaller(fake)
        fake.installer = installer
        return fake to installer
    }

    @Test fun downloadsChecksAndOpensTheInstaller() = runTest {
        val (fake, installer) = setup()
        installer.install(update)
        assertEquals(listOf<InstallState>(InstallState.Downloading(0.5f)), fake.seen)
        assertEquals(1, fake.downloads)
        assertEquals(1, fake.launches)
        assertEquals(InstallState.Ready, installer.state.value)
    }

    @Test fun installAgainReusesTheDownloadedFile() = runTest {
        val (fake, installer) = setup()
        installer.install(update)
        installer.install(update)
        assertEquals(1, fake.downloads)
        assertEquals(2, fake.launches)
    }

    @Test fun withoutPermissionItAsksThenCarriesOnWhenAllowed() = runTest {
        val (fake, installer) = setup { allowed = false }
        installer.install(update)
        assertEquals(InstallState.NeedsPermission, installer.state.value)
        assertEquals(1, fake.permissionOpens)
        assertEquals(0, fake.downloads)

        installer.onResume() // came back without turning it on
        assertEquals(InstallState.NeedsPermission, installer.state.value)
        assertEquals(0, fake.downloads)

        fake.allowed = true
        installer.onResume()
        assertEquals(InstallState.Ready, installer.state.value)
        assertEquals(1, fake.launches)

        installer.onResume() // nothing left waiting
        assertEquals(1, fake.launches)
    }

    @Test fun aFailedDownloadFailsAndLeavesNoFile() = runTest {
        val (fake, installer) = setup { downloadOk = false }
        installer.install(update)
        assertEquals(InstallState.Failed, installer.state.value)
        assertEquals(0, fake.launches)
        assertEquals(false, fake.apkFile("0.9.86").exists())
    }

    @Test fun theWrongFileIsDeletedAndNeverInstalled() = runTest {
        val (fake, installer) = setup { expected = false }
        installer.install(update)
        assertEquals(InstallState.Failed, installer.state.value)
        assertEquals(0, fake.launches)
        assertEquals(false, fake.apkFile("0.9.86").exists())
    }

    @Test fun aLinkOutsideTheReleasesIsRefusedBeforeAnything() = runTest {
        val (fake, installer) = setup()
        installer.install(update.copy(apkUrl = "https://example.com/Whimbrel-0.9.86.apk"))
        assertEquals(InstallState.Failed, installer.state.value)
        assertEquals(0, fake.downloads + fake.permissionOpens + fake.launches)
    }

    @Test fun anInstallerThatWontOpenFails() = runTest {
        val (_, installer) = setup { launchOk = false }
        installer.install(update)
        assertEquals(InstallState.Failed, installer.state.value)
    }
}
