package app.asrsafe

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.BatteryManager
import android.os.Build
import android.provider.CallLog
import android.provider.ContactsContract
import android.provider.Telephony
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * Нативный read-only экспортёр Android-данных на чистом Kotlin (ADR-016).
 *
 * Экспортирует снимки состояния устройства, контактов (.vcf), SMS/звонков (JSON,
 * только при выданных разрешениях) и списка пакетов в `filesDir/AsrSafe/device_bridge/`
 * для чтения из Rust-слоя `platform::android::phone_source`.
 * Никогда не удаляет и не изменяет пользовательские данные на смартфоне.
 */
object AsrSafeDeviceExporter {
    const val BRIDGE_DIR = "device_bridge"
    const val EXPORTS_DIR = "exports"
    const val STATUS_FILE = "status.json"
    const val REQUEST_FLAG = ".export_request"

    fun bridgeDir(context: Context): File =
        File(File(context.filesDir, "AsrSafe"), BRIDGE_DIR).apply { mkdirs() }

    private fun exportsDir(context: Context): File =
        File(bridgeDir(context), EXPORTS_DIR).apply { mkdirs() }

    private fun hasPerm(context: Context, permission: String): Boolean =
        context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    private fun hasMediaPermission(context: Context): Boolean =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            hasPerm(context, Manifest.permission.READ_MEDIA_IMAGES) ||
                hasPerm(context, Manifest.permission.READ_MEDIA_VIDEO)
        } else {
            hasPerm(context, Manifest.permission.READ_EXTERNAL_STORAGE)
        }

    private fun isOnWifi(context: Context): Boolean {
        val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        val network = cm.activeNetwork ?: return false
        val caps = cm.getNetworkCapabilities(network) ?: return false
        return caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
    }

    private fun hasSuBinary(): Boolean {
        val candidates = listOf(
            "/system/bin/su",
            "/system/xbin/su",
            "/sbin/su",
            "/system/app/Superuser.apk",
        )
        return candidates.any { File(it).exists() }
    }

    /** Обновляет `status.json` с батареей, Wi-Fi, зарядкой, температурой и выданными правами. */
    fun refreshStatus(context: Context) {
        val intent = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        val level = intent?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = intent?.getIntExtra(BatteryManager.EXTRA_SCALE, 100) ?: 100
        val batteryPct = if (level >= 0 && scale > 0) (level * 100 / scale) else 100
        val status = intent?.getIntExtra(BatteryManager.EXTRA_STATUS, -1) ?: -1
        val isCharging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
            status == BatteryManager.BATTERY_STATUS_FULL
        val tempTenths = intent?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 300) ?: 300

        val json = JSONObject().apply {
            put("battery_pct", batteryPct)
            put("is_charging", isCharging)
            put("is_wifi", isOnWifi(context))
            put("temp_c", tempTenths / 10.0)
            put("android_sdk", Build.VERSION.SDK_INT)
            put("model", Build.MODEL ?: "Android")
            put("manufacturer", Build.MANUFACTURER ?: "")
            put("perm_media", hasMediaPermission(context))
            put("perm_contacts", hasPerm(context, Manifest.permission.READ_CONTACTS))
            put("perm_sms", hasPerm(context, Manifest.permission.READ_SMS))
            put("perm_call_log", hasPerm(context, Manifest.permission.READ_CALL_LOG))
            put("has_root", hasSuBinary())
        }
        File(bridgeDir(context), STATUS_FILE).writeText(json.toString(2))
    }

    /** Выполняет безопасный read-only экспорт всех разрешённых категорий по запросу Rust. */
    fun runAllExports(context: Context) {
        refreshStatus(context)
        val outDir = exportsDir(context)
        exportPackagesJson(context, File(outDir, "packages.json"))
        if (hasPerm(context, Manifest.permission.READ_CONTACTS)) {
            exportContactsVcf(context, File(outDir, "contacts.vcf"))
        }
        exportSmsAndCallsJson(context, File(outDir, "sms_and_calls.json"))
        File(bridgeDir(context), REQUEST_FLAG).delete()
    }

    private fun exportContactsVcf(context: Context, outFile: File) {
        val sb = StringBuilder()
        val projection = arrayOf(
            ContactsContract.Contacts.DISPLAY_NAME_PRIMARY,
            ContactsContract.Contacts.LOOKUP_KEY,
        )
        runCatching {
            context.contentResolver.query(
                ContactsContract.Contacts.CONTENT_URI,
                projection,
                null,
                null,
                null,
            )?.use { cursor ->
                val lookupIdx = cursor.getColumnIndex(ContactsContract.Contacts.LOOKUP_KEY)
                while (cursor.moveToNext()) {
                    if (lookupIdx < 0) continue
                    val lookup = cursor.getString(lookupIdx) ?: continue
                    val uri = ContactsContract.Contacts.CONTENT_VCARD_URI.buildUpon()
                        .appendPath(lookup)
                        .build()
                    context.contentResolver.openInputStream(uri)?.use { stream ->
                        sb.append(stream.bufferedReader().readText())
                        if (!sb.endsWith("\n")) sb.append('\n')
                    }
                }
            }
            if (sb.isNotEmpty()) {
                outFile.writeText(sb.toString())
            }
        }
    }

    private fun exportSmsAndCallsJson(context: Context, outFile: File) {
        val root = JSONObject()
        val smsArr = JSONArray()
        if (hasPerm(context, Manifest.permission.READ_SMS)) {
            runCatching {
                context.contentResolver.query(
                    Telephony.Sms.CONTENT_URI,
                    arrayOf(Telephony.Sms.ADDRESS, Telephony.Sms.DATE, Telephony.Sms.TYPE, Telephony.Sms.BODY),
                    null,
                    null,
                    "${Telephony.Sms.DATE} DESC",
                )?.use { c ->
                    var count = 0
                    while (c.moveToNext() && count < 5000) {
                        smsArr.put(JSONObject().apply {
                            put("address", c.getString(0) ?: "")
                            put("date_ms", c.getLong(1))
                            put("type", c.getInt(2))
                            put("body", c.getString(3) ?: "")
                        })
                        count++
                    }
                }
            }
        }

        val callsArr = JSONArray()
        if (hasPerm(context, Manifest.permission.READ_CALL_LOG)) {
            runCatching {
                context.contentResolver.query(
                    CallLog.Calls.CONTENT_URI,
                    arrayOf(CallLog.Calls.NUMBER, CallLog.Calls.DATE, CallLog.Calls.DURATION, CallLog.Calls.TYPE),
                    null,
                    null,
                    "${CallLog.Calls.DATE} DESC",
                )?.use { c ->
                    var count = 0
                    while (c.moveToNext() && count < 5000) {
                        callsArr.put(JSONObject().apply {
                            put("number", c.getString(0) ?: "")
                            put("date_ms", c.getLong(1))
                            put("duration_sec", c.getLong(2))
                            put("type", c.getInt(3))
                        })
                        count++
                    }
                }
            }
        }

        root.put("sms_permitted", hasPerm(context, Manifest.permission.READ_SMS))
        root.put("calls_permitted", hasPerm(context, Manifest.permission.READ_CALL_LOG))
        root.put("sms", smsArr)
        root.put("calls", callsArr)
        outFile.writeText(root.toString())
    }

    private fun exportPackagesJson(context: Context, outFile: File) {
        val pm = context.packageManager
        val list = pm.getInstalledPackages(0)
        val arr = JSONArray()
        for (pi in list) {
            val appInfo = pi.applicationInfo ?: continue
            val isSystem = (appInfo.flags and android.content.pm.ApplicationInfo.FLAG_SYSTEM) != 0
            val obbDir = File("/sdcard/Android/obb/${pi.packageName}")
            val apkPaths = JSONArray().apply {
                appInfo.sourceDir?.let { put(it) }
                appInfo.splitSourceDirs?.forEach { put(it) }
            }
            val verCode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                pi.longVersionCode
            } else {
                @Suppress("DEPRECATION")
                pi.versionCode.toLong()
            }
            arr.put(JSONObject().apply {
                put("package_name", pi.packageName)
                put("version_name", pi.versionName ?: "")
                put("version_code", verCode)
                put("is_system", isSystem)
                put("apk_paths", apkPaths)
                put("has_obb", obbDir.isDirectory)
            })
        }
        outFile.writeText(arr.toString())
    }
}
