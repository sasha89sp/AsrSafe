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
 * запрашивает базовые read-only разрешения и запускает `AsrSafeForegroundService`.
 */
class MainActivity : NativeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        // Передаём реальный приватный каталог приложения в слой platform::android
        Os.setenv("ASRSAFE_FILES_DIR", filesDir.absolutePath, true)
        super.onCreate(savedInstanceState)

        requestReadOnlyPermissions()
        AsrSafeDeviceExporter.refreshStatus(this)

        val serviceIntent = Intent(this, AsrSafeForegroundService::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            startForegroundService(serviceIntent)
        } else {
            startService(serviceIntent)
        }
    }

    override fun onResume() {
        super.onResume()
        AsrSafeDeviceExporter.refreshStatus(this)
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
