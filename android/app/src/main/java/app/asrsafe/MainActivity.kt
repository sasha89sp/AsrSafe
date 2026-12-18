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
 * Устанавливает `ASRSAFE_FILES_DIR` до загрузки библиотеки и запускает
 * `AsrSafeForegroundService` для удержания `PARTIAL_WAKE_LOCK` при синхронизации.
 */
class MainActivity : NativeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        // Передаём реальный приватный каталог приложения в слой platform::android
        Os.setenv("ASRSAFE_FILES_DIR", filesDir.absolutePath, true)
        super.onCreate(savedInstanceState)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                != PackageManager.PERMISSION_GRANTED
            ) {
                requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1001)
            }
        }

        val serviceIntent = Intent(this, AsrSafeForegroundService::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            startForegroundService(serviceIntent)
        } else {
            startService(serviceIntent)
        }
    }
}
