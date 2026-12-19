package app.asrsafe

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import java.io.File

/**
 * Обработчик запроса установки проверенного APK (маркер `AsrSafe/.install_apk_request`).
 * Проверяет разрешение `REQUEST_INSTALL_PACKAGES` и открывает системный установщик
 * через read-only URI `AsrSafeApkProvider`.
 */
object AsrSafeApkInstaller {
    const val INSTALL_FLAG = ".install_apk_request"
    private const val APK_MIME = "application/vnd.android.package-archive"

    fun handleInstallRequest(context: Context, flagFile: File) {
        if (!flagFile.isFile) return
        val rawPath = runCatching { flagFile.readText().trim() }.getOrNull().orEmpty()
        flagFile.delete()
        if (rawPath.isEmpty()) return

        val updatesRoot = File(File(context.filesDir, "AsrSafe"), "Updates").canonicalFile
        val target = runCatching { File(rawPath).canonicalFile }.getOrNull() ?: return
        val allowedPrefix = updatesRoot.path + File.separator
        if (!target.path.startsWith(allowedPrefix)) return
        if (!target.isFile || !target.name.lowercase().endsWith(".apk")) return

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            !context.packageManager.canRequestPackageInstalls()
        ) {
            val permIntent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${context.packageName}"),
            ).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            runCatching { context.startActivity(permIntent) }
            return
        }

        val uri = Uri.Builder()
            .scheme("content")
            .authority(AsrSafeApkProvider.AUTHORITY)
            .appendPath(target.name)
            .build()

        val installIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, APK_MIME)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        runCatching { context.startActivity(installIntent) }
    }
}
