package app.asrsafe

import android.Manifest
import android.app.NativeActivity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.system.Os

/**
 * Основная точка входа Android для нативного UI Slint (`libasrsafe_app.so`).
 * Устанавливает `ASRSAFE_FILES_DIR`, обновляет снимок состояния устройства,
 * запрашивает базовые и (по кнопке в UI) расширенные read-only разрешения
 * и запускает `AsrSafeForegroundService`.
 */
class MainActivity : NativeActivity() {
    companion object {
        const val REQUEST_PERMS_FLAG = ".request_perms_flag"
        const val EXTRA_REQUEST_SENSITIVE_PERMS = "asrsafe_request_sensitive_perms"
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        // Передаём реальный приватный каталог приложения в слой platform::android
        Os.setenv("ASRSAFE_FILES_DIR", filesDir.absolutePath, true)
        super.onCreate(savedInstanceState)

        requestReadOnlyPermissions()
        handleSensitivePermsIntent(intent)
        AsrSafeDeviceExporter.refreshStatus(this)

        val serviceIntent = Intent(this, AsrSafeForegroundService::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            startForegroundService(serviceIntent)
        } else {
            startService(serviceIntent)
        }
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleSensitivePermsIntent(intent)
    }

    override fun onResume() {
        super.onResume()
        AsrSafeDeviceExporter.refreshStatus(this)
    }

    private fun handleSensitivePermsIntent(intent: Intent?) {
        if (intent?.getBooleanExtra(EXTRA_REQUEST_SENSITIVE_PERMS, false) != true) return
        intent.removeExtra(EXTRA_REQUEST_SENSITIVE_PERMS)
        val sensitive = listOf(
            Manifest.permission.READ_CONTACTS,
            Manifest.permission.READ_SMS,
            Manifest.permission.READ_CALL_LOG,
        )
        val missing = sensitive.filter {
            checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED
        }
        if (missing.isNotEmpty()) {
            requestPermissions(missing.toTypedArray(), 1002)
        }
    }

    private fun requestReadOnlyPermissions() {
        val needed = mutableListOf<String>()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            needed += Manifest.permission.POST_NOTIFICATIONS
            needed += Manifest.permission.READ_MEDIA_IMAGES
            needed += Manifest.permission.READ_MEDIA_VIDEO
            needed += Manifest.permission.READ_MEDIA_AUDIO
        } else {
            needed += Manifest.permission.READ_EXTERNAL_STORAGE
        }
        val missing = needed.filter {
            checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED
        }
        if (missing.isNotEmpty()) {
            requestPermissions(missing.toTypedArray(), 1001)
        }
    }
}
