package com.mpointer.whimbrel.mobile.update

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.core.content.FileProvider
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext

/** Where the in-app update stands, as the Today banner shows it. */
sealed class InstallState {
    /** Nothing started: the banner offers Install. */
    object Idle : InstallState()

    /** Android needs "Install unknown apps" turned on for Whimbrel first. */
    object NeedsPermission : InstallState()

    /** [fraction] is 0..1, or null while the size is unknown. */
    data class Downloading(val fraction: Float?) : InstallState()

    /** The file is here and Android's installer has been opened; Install opens it again without a new download. */
    object Ready : InstallState()

    /** Download or check failed; the banner offers Try again and the browser download. */
    object Failed : InstallState()
}

/**
 * The phone side of an in-app update: download the release's APK, check it is Whimbrel at that version, and hand it
 * to Android's installer, which asks the person to confirm (an app from outside a store can't install silently) and
 * refuses a file not signed with the same key as the installed app. Every Android call sits behind [Platform], so
 * the steps are tested without a phone.
 */
class UpdateInstaller(private val platform: Platform) {
    interface Platform {
        /** Whether "Install unknown apps" is on for Whimbrel. */
        fun canInstall(): Boolean
        /** Opens the system page where that setting lives. */
        fun openInstallPermission()
        /** Where the APK for [version] is kept (the app's cache, so Android can clear it). */
        fun apkFile(version: String): File
        /** Downloads [url] into [into]; false on any failure. [progress] gets 0..1, or null while the size is unknown. */
        suspend fun download(url: String, into: File, progress: (Float?) -> Unit): Boolean
        /** True when [file] is a Whimbrel APK whose version is [version]. */
        fun isExpectedApk(file: File, version: String): Boolean
        /** Opens Android's installer on [file]; false if it could not be opened. */
        fun launchInstaller(file: File): Boolean
    }

    private val _state = MutableStateFlow<InstallState>(InstallState.Idle)
    val state: StateFlow<InstallState> = _state.asStateFlow()

    /** The update waiting on the permission page, continued by [onResume] once the permission is on. */
    private var waiting: AvailableUpdate? = null

    /** The banner's Install (and Try again). */
    suspend fun install(update: AvailableUpdate) {
        if (_state.value is InstallState.Downloading) return
        if (!UpdateCheck.isAllowedApkUrl(update.apkUrl)) {
            _state.value = InstallState.Failed
            return
        }
        if (!platform.canInstall()) {
            waiting = update
            _state.value = InstallState.NeedsPermission
            platform.openInstallPermission()
            return
        }
        waiting = null
        val file = platform.apkFile(update.version)
        if (!(file.isFile && platform.isExpectedApk(file, update.version))) {
            file.delete()
            _state.value = InstallState.Downloading(null)
            val ok = platform.download(update.apkUrl, file) { _state.value = InstallState.Downloading(it) }
            if (!ok || !platform.isExpectedApk(file, update.version)) {
                file.delete()
                _state.value = InstallState.Failed
                return
            }
        }
        _state.value = if (platform.launchInstaller(file)) InstallState.Ready else InstallState.Failed
    }

    /** The banner's Allow: opens the permission page again. */
    fun openPermission() = platform.openInstallPermission()

    /** Back from the permission page: carries on if the permission was turned on, otherwise keeps asking. */
    suspend fun onResume() {
        val update = waiting ?: return
        if (_state.value == InstallState.NeedsPermission && platform.canInstall()) install(update)
    }
}

/** The real [UpdateInstaller.Platform]. */
class AndroidInstallerPlatform(private val context: Context) : UpdateInstaller.Platform {
    private val dir get() = File(context.cacheDir, DIR)

    override fun canInstall() = context.packageManager.canRequestPackageInstalls()

    override fun openInstallPermission() {
        runCatching {
            context.startActivity(
                Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${context.packageName}"))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
        }
    }

    override fun apkFile(version: String) = File(dir, "Whimbrel-$version.apk")

    override suspend fun download(url: String, into: File, progress: (Float?) -> Unit): Boolean = withContext(Dispatchers.IO) {
        val part = File(into.path + ".part")
        try {
            into.parentFile?.mkdirs()
            val c = URL(url).openConnection() as HttpURLConnection // follows GitHub's https redirect to its file host
            c.connectTimeout = 15_000
            c.readTimeout = 30_000
            c.setRequestProperty("User-Agent", "Whimbrel-Android")
            try {
                if (c.responseCode != 200) return@withContext false
                val total = c.contentLengthLong.takeIf { it > 0 }
                var done = 0L
                var lastShown = -1
                c.inputStream.use { input ->
                    part.outputStream().use { out ->
                        val buf = ByteArray(64 * 1024)
                        while (true) {
                            val n = input.read(buf)
                            if (n < 0) break
                            out.write(buf, 0, n)
                            done += n
                            if (done > MAX_BYTES) return@withContext false
                            val pct = total?.let { (done * 100 / it).toInt() } ?: -1
                            if (pct != lastShown) {
                                lastShown = pct
                                withContext(Dispatchers.Main) { progress(total?.let { done.toFloat() / it }) }
                            }
                        }
                    }
                }
                if (total != null && done != total) return@withContext false
            } finally {
                c.disconnect()
            }
            part.renameTo(into)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            false
        } finally {
            part.delete()
        }
    }

    override fun isExpectedApk(file: File, version: String): Boolean = runCatching {
        val info = context.packageManager.getPackageArchiveInfo(file.path, 0) ?: return false
        info.packageName == context.packageName && info.versionName == version
    }.getOrDefault(false)

    override fun launchInstaller(file: File): Boolean = runCatching {
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.updates", file)
        context.startActivity(
            Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK),
        )
        true
    }.getOrDefault(false)

    /** Removes downloaded APKs for this version or older: once installed they are only taking space. */
    fun cleanUp(installed: String) {
        dir.listFiles()?.forEach { f ->
            val v = f.name.removePrefix("Whimbrel-").removeSuffix(".apk").removeSuffix(".part")
            if (!UpdateCheck.isNewer(v, installed)) f.delete()
        }
    }

    companion object {
        const val DIR = "updates"
        /** Far above any real APK (about 60 MB); stops a wrong or endless response from filling the phone. */
        private const val MAX_BYTES = 400L * 1024 * 1024
    }
}
