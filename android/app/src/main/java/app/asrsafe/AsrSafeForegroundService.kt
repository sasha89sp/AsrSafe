package app.asrsafe

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.FileObserver
import android.os.IBinder
import android.os.PowerManager
import java.io.File

/**
 * Foreground Service для фоновой синхронизации AsrSafe.
 * Следит за маркером `AsrSafe/.wake_lock_active` (которым управляет Rust-слой `platform::android`)
 * и безопасно удерживает/отпускает `PowerManager.PARTIAL_WAKE_LOCK`.
 */
class AsrSafeForegroundService : Service() {
    companion object {
        private const val CHANNEL_ID = "asrsafe_sync_channel"
        private const val NOTIFICATION_ID = 4201
        private const val WAKE_FLAG_NAME = ".wake_lock_active"
    }

    private var wakeLock: PowerManager.WakeLock? = null
    private var observer: FileObserver? = null
    private var bridgeObserver: FileObserver? = null

    override fun onCreate() {
        super.onCreate()
        createChannel()
        val notification = buildNotification("AsrSafe готов к синхронизации")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
        AsrSafeDeviceExporter.refreshStatus(this)
        startFlagObserver()
        startBridgeObserver()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        syncWakeLockFromMarker()
        AsrSafeDeviceExporter.refreshStatus(this)
        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        observer?.stopWatching()
        observer = null
        bridgeObserver?.stopWatching()
        bridgeObserver = null
        releaseWakeLock()
        super.onDestroy()
    }

    private fun dataDir(): File = File(filesDir, "AsrSafe").apply { mkdirs() }

    private fun startFlagObserver() {
        val dir = dataDir()
        val mask = FileObserver.CREATE or FileObserver.DELETE or FileObserver.MODIFY or FileObserver.MOVED_TO
        val handleEvent = { event: Int, path: String? ->
            if (path == null || path == WAKE_FLAG_NAME) {
                syncWakeLockFromMarker()
            }
            val writeEvent = (event and (FileObserver.CREATE or FileObserver.MODIFY or FileObserver.MOVED_TO)) != 0
            if (writeEvent && path == AsrSafeApkInstaller.INSTALL_FLAG) {
                Thread {
                    AsrSafeApkInstaller.handleInstallRequest(
                        this,
                        File(dir, AsrSafeApkInstaller.INSTALL_FLAG),
                    )
                }.start()
            }
            if (writeEvent && path == MainActivity.REQUEST_PERMS_FLAG) {
                File(dir, MainActivity.REQUEST_PERMS_FLAG).delete()
                val reqIntent = Intent(this, MainActivity::class.java).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                    putExtra(MainActivity.EXTRA_REQUEST_SENSITIVE_PERMS, true)
                }
                runCatching { startActivity(reqIntent) }
            }
        }
        observer = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            object : FileObserver(dir, mask) {
                override fun onEvent(event: Int, path: String?) {
                    handleEvent(event, path)
                }
            }
        } else {
            @Suppress("DEPRECATION")
            object : FileObserver(dir.absolutePath, mask) {
                override fun onEvent(event: Int, path: String?) {
                    handleEvent(event, path)
                }
            }
        }
        observer?.startWatching()
        syncWakeLockFromMarker()
    }

    private fun startBridgeObserver() {
        val dir = AsrSafeDeviceExporter.bridgeDir(this)
        val mask = FileObserver.CREATE or FileObserver.MOVED_TO or FileObserver.MODIFY
        val onTrigger = {
            Thread {
                updateNotification("Обновление снимка устройства (read-only)...")
                AsrSafeDeviceExporter.runAllExports(this)
                updateNotification("Снимок устройства готов")
            }.start()
        }
        bridgeObserver = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            object : FileObserver(dir, mask) {
                override fun onEvent(event: Int, path: String?) {
                    if (path == AsrSafeDeviceExporter.REQUEST_FLAG) onTrigger()
                }
            }
        } else {
            @Suppress("DEPRECATION")
            object : FileObserver(dir.absolutePath, mask) {
                override fun onEvent(event: Int, path: String?) {
                    if (path == AsrSafeDeviceExporter.REQUEST_FLAG) onTrigger()
                }
            }
        }
        bridgeObserver?.startWatching()
    }

    private fun syncWakeLockFromMarker() {
        val active = File(dataDir(), WAKE_FLAG_NAME).exists()
        if (active) acquireWakeLock() else releaseWakeLock()
    }

    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) return
        val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "AsrSafe::SyncWakeLock").apply {
            setReferenceCounted(false)
            acquire(60 * 60 * 1000L) // предохранительный лимит 1 час
        }
        updateNotification("Идёт защищённая синхронизация (WakeLock активен)")
    }

    private fun releaseWakeLock() {
        wakeLock?.let { wl ->
            if (wl.isHeld) {
                wl.release()
            }
        }
        wakeLock = null
        updateNotification("AsrSafe готов к синхронизации")
    }

    private fun createChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val nm = getSystemService(NotificationManager::class.java)
            val channel = NotificationChannel(
                CHANNEL_ID,
                "AsrSafe Sync",
                NotificationManager.IMPORTANCE_LOW,
            )
            nm.createNotificationChannel(channel)
        }
    }

    private fun buildNotification(text: String): Notification {
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        return builder
            .setContentTitle("AsrSafe")
            .setContentText(text)
            .setSmallIcon(android.R.drawable.ic_lock_lock)
            .setOngoing(true)
            .build()
    }

    private fun updateNotification(text: String) {
        val nm = getSystemService(NotificationManager::class.java)
        nm.notify(NOTIFICATION_ID, buildNotification(text))
    }
}
