package app.asrsafe

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.File
import java.io.FileNotFoundException

/**
 * Минимальный zero-dependency read-only ContentProvider для безопасной передачи
 * проверенного APK из `filesDir/AsrSafe/Updates/` системному установщику Android.
 */
class AsrSafeApkProvider : ContentProvider() {
    companion object {
        const val AUTHORITY = "app.asrsafe.apkprovider"
        private const val APK_MIME = "application/vnd.android.package-archive"
    }

    override fun onCreate(): Boolean = true

    override fun getType(uri: Uri): String = APK_MIME

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?,
    ): Cursor {
        val file = resolveSafeApk(uri)
        val cols = projection ?: arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        val cursor = MatrixCursor(cols, 1)
        val row = Array<Any?>(cols.size) { idx ->
            when (cols[idx]) {
                OpenableColumns.DISPLAY_NAME -> file.name
                OpenableColumns.SIZE -> file.length()
                else -> null
            }
        }
        cursor.addRow(row)
        return cursor
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") {
            throw SecurityException("AsrSafeApkProvider допускает только чтение")
        }
        val file = resolveSafeApk(uri)
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun insert(uri: Uri, values: ContentValues?): Uri? =
        throw UnsupportedOperationException("Только чтение")

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int =
        throw UnsupportedOperationException("Только чтение")

    override fun update(
        uri: Uri,
        values: ContentValues?,
        selection: String?,
        selectionArgs: Array<out String>?,
    ): Int = throw UnsupportedOperationException("Только чтение")

    private fun resolveSafeApk(uri: Uri): File {
        val ctx = context ?: throw FileNotFoundException("Context недоступен")
        val name = uri.lastPathSegment
            ?: throw SecurityException("Некорректный URI обновления")
        val updatesRoot = File(File(ctx.filesDir, "AsrSafe"), "Updates").canonicalFile
        val target = File(updatesRoot, name).canonicalFile
        val allowedPrefix = updatesRoot.path + File.separator
        if (!target.path.startsWith(allowedPrefix)) {
            throw SecurityException("Доступ разрешён только к каталогу AsrSafe/Updates")
        }
        if (!target.name.lowercase().endsWith(".apk")) {
            throw SecurityException("Разрешена раздача только файлов .apk")
        }
        if (!target.isFile) {
            throw FileNotFoundException("APK не найден: ${target.name}")
        }
        return target
    }
}
