#!/usr/bin/env python3
import pathlib
import sys

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
ANDROID_APP_DIR = REPO_ROOT / "src-tauri" / "gen" / "android" / "app"
GRADLE_FILE = ANDROID_APP_DIR / "build.gradle.kts"
MANIFEST_FILE = ANDROID_APP_DIR / "src" / "main" / "AndroidManifest.xml"
JAVA_PKG_DIR = (
    ANDROID_APP_DIR / "src" / "main" / "java" / "org" / "unburger" / "modupdater"
)
MAIN_ACTIVITY_FILE = JAVA_PKG_DIR / "MainActivity.kt"
SAF_BRIDGE_FILE = JAVA_PKG_DIR / "SafBridge.kt"
UPDATE_WORKER_FILE = JAVA_PKG_DIR / "ModUpdateWorker.kt"
PROGUARD_FILE = ANDROID_APP_DIR / "proguard-rules.pro"
THEMES_FILE = ANDROID_APP_DIR / "src" / "main" / "res" / "values" / "themes.xml"
PROPS_FILE = REPO_ROOT / ".local" / "signing" / "keystore.properties"

SIGNING_MARKER = "// unburger-release-signing"
WORKMANAGER_DEP = '    implementation("androidx.work:work-runtime-ktx:2.10.0")'

SIGNING_LOADER = f"""{SIGNING_MARKER}
val releaseKeystorePropsFile = rootProject.file("../../../.local/signing/keystore.properties")
val releaseKeystoreProps = Properties()
if (releaseKeystorePropsFile.exists()) {{
    releaseKeystorePropsFile.inputStream().use {{ releaseKeystoreProps.load(it) }}
}}
"""

SIGNING_CONFIG_BLOCK = """
    signingConfigs {
        create("release") {
            if (releaseKeystorePropsFile.exists()) {
                storeFile = rootProject.file("../../../.local/signing/" + releaseKeystoreProps.getProperty("storeFile"))
                storePassword = releaseKeystoreProps.getProperty("storePassword")
                keyAlias = releaseKeystoreProps.getProperty("keyAlias")
                keyPassword = releaseKeystoreProps.getProperty("keyPassword")
            }
        }
    }
"""

MAIN_ACTIVITY_KT = """package org.unburger.modupdater

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.Settings
import android.view.View
import android.view.WindowManager
import android.webkit.WebView
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import org.json.JSONObject

class MainActivity : TauriActivity() {
  private var webViewRef: WebView? = null
  private var pendingTreeCallbackId: String? = null
  private var pendingFileCallbackId: String? = null
  private var pendingPermCallbackId: String? = null
  private var pendingAllFilesCallbackId: String? = null
  private val safBridge: SafBridge by lazy { SafBridge(this) }
  private lateinit var openTreeLauncher: ActivityResultLauncher<Intent>
  private lateinit var openFileLauncher: ActivityResultLauncher<Intent>
  private lateinit var permissionLauncher: ActivityResultLauncher<Array<String>>
  private lateinit var allFilesLauncher: ActivityResultLauncher<Intent>

  override fun onCreate(savedInstanceState: Bundle?) {
    openTreeLauncher = registerForActivityResult(
      ActivityResultContracts.StartActivityForResult()
    ) { result ->
      val cbId = pendingTreeCallbackId
      pendingTreeCallbackId = null
      if (cbId == null) return@registerForActivityResult

      if (result.resultCode == Activity.RESULT_OK && result.data?.data != null) {
        val uri = result.data!!.data!!
        val takeFlags = (result.data!!.flags and
          (Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION))
          .let { f ->
            if (f == 0) Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION else f
          }
        try {
          contentResolver.takePersistableUriPermission(uri, takeFlags)
        } catch (_: SecurityException) {
          // Keep session-scoped URI access if persistable grant is unsupported.
        }
        val directPath = safBridge.tryResolveDirectPath(uri)
        val payload = JSONObject()
        payload.put("ok", true)
        payload.put("uri", directPath ?: uri.toString())
        payload.put("direct", directPath != null)
        payload.put("label", directPath ?: safBridge.describeTreeUri(uri))
        deliverJsCallback(cbId, payload.toString())
      } else {
        val payload = JSONObject()
        payload.put("ok", false)
        payload.put("cancelled", true)
        deliverJsCallback(cbId, payload.toString())
      }
    }

    openFileLauncher = registerForActivityResult(
      ActivityResultContracts.StartActivityForResult()
    ) { result ->
      val cbId = pendingFileCallbackId
      pendingFileCallbackId = null
      if (cbId == null) return@registerForActivityResult

      if (result.resultCode == Activity.RESULT_OK && result.data?.data != null) {
        val uri = result.data!!.data!!
        val takeFlags = (result.data!!.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION)
          .let { f -> if (f == 0) Intent.FLAG_GRANT_READ_URI_PERMISSION else f }
        try {
          contentResolver.takePersistableUriPermission(uri, takeFlags)
        } catch (_: SecurityException) {
          // Session-scoped read permission is still valid for the picked document.
        }
        val directPath = safBridge.tryResolveDirectFilePath(uri)
        val displayName = safBridge.queryDisplayName(uri)
        val payload = JSONObject()
        payload.put("ok", true)
        payload.put("uri", directPath ?: uri.toString())
        payload.put("direct", directPath != null)
        payload.put("name", displayName)
        payload.put("label", directPath ?: displayName)
        deliverJsCallback(cbId, payload.toString())
      } else {
        val payload = JSONObject()
        payload.put("ok", false)
        payload.put("cancelled", true)
        deliverJsCallback(cbId, payload.toString())
      }
    }

    permissionLauncher = registerForActivityResult(
      ActivityResultContracts.RequestMultiplePermissions()
    ) { grants ->
      val cbId = pendingPermCallbackId
      pendingPermCallbackId = null
      if (cbId == null) return@registerForActivityResult
      val allGranted = grants.values.all { it }
      val payload = JSONObject()
      payload.put("ok", true)
      payload.put("granted", allGranted)
      deliverJsCallback(cbId, payload.toString())
    }

    allFilesLauncher = registerForActivityResult(
      ActivityResultContracts.StartActivityForResult()
    ) { _ ->
      val cbId = pendingAllFilesCallbackId
      pendingAllFilesCallbackId = null
      if (cbId == null) return@registerForActivityResult
      val granted = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        Environment.isExternalStorageManager()
      } else {
        true
      }
      val payload = JSONObject()
      payload.put("ok", true)
      payload.put("granted", granted)
      deliverJsCallback(cbId, payload.toString())
    }

    super.onCreate(savedInstanceState)

    WindowCompat.setDecorFitsSystemWindows(window, false)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
      window.attributes.layoutInDisplayCutoutMode =
        WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
    }
    applyImmersiveFullscreen()
    val contentView = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(contentView) { view, insets ->
      val cutout = insets.getInsets(WindowInsetsCompat.Type.displayCutout())
      view.setPadding(cutout.left, cutout.top, cutout.right, cutout.bottom)
      insets
    }
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webViewRef = webView
    webView.addJavascriptInterface(safBridge, "UnburgerSaf")
  }

  internal fun launchDirectoryPicker(callbackId: String) {
    runOnUiThread {
      pendingTreeCallbackId = callbackId
      val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
        addFlags(
          Intent.FLAG_GRANT_READ_URI_PERMISSION or
            Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
            Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION or
            Intent.FLAG_GRANT_PREFIX_URI_PERMISSION
        )
      }
      openTreeLauncher.launch(intent)
    }
  }

  internal fun launchFilePicker(callbackId: String) {
    runOnUiThread {
      pendingFileCallbackId = callbackId
      val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
        addCategory(Intent.CATEGORY_OPENABLE)
        type = "*/*"
        addFlags(
          Intent.FLAG_GRANT_READ_URI_PERMISSION or
            Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
        )
      }
      openFileLauncher.launch(intent)
    }
  }

  internal fun launchPermissionsRequest(callbackId: String, permissions: Array<String>) {
    runOnUiThread {
      pendingPermCallbackId = callbackId
      permissionLauncher.launch(permissions)
    }
  }

  internal fun launchAllFilesAccessSettings(callbackId: String) {
    runOnUiThread {
      pendingAllFilesCallbackId = callbackId
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        try {
          val intent = Intent(
            Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
            Uri.parse("package:$packageName")
          )
          allFilesLauncher.launch(intent)
        } catch (_: Exception) {
          val fallback = Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)
          allFilesLauncher.launch(fallback)
        }
      } else {
        pendingAllFilesCallbackId = null
        val payload = JSONObject().apply {
          put("ok", true)
          put("granted", true)
        }
        deliverJsCallback(callbackId, payload.toString())
      }
    }
  }

  internal fun deliverJsCallback(callbackId: String, jsonPayload: String) {
    if (isDestroyed || isFinishing) return
    val quotedId = JSONObject.quote(callbackId)
    val quotedPayload = JSONObject.quote(jsonPayload)
    val script = "window.__unburgerSafResolve && window.__unburgerSafResolve($quotedId, $quotedPayload);"
    runOnUiThread {
      if (!isDestroyed && !isFinishing) {
        try {
          webViewRef?.evaluateJavascript(script, null)
        } catch (_: Throwable) {
          // Ignore if WebView was detached mid-callback.
        }
      }
    }
  }

  internal fun deliverJsProgress(callbackId: String, current: Int, total: Int, detail: String) {
    if (isDestroyed || isFinishing) return
    val quotedId = JSONObject.quote(callbackId)
    val payload = JSONObject().apply {
      put("current", current)
      put("total", total)
      put("detail", detail)
    }.toString()
    val quotedPayload = JSONObject.quote(payload)
    val script = "window.__unburgerSafProgress && window.__unburgerSafProgress($quotedId, $quotedPayload);"
    runOnUiThread {
      if (!isDestroyed && !isFinishing) {
        try {
          webViewRef?.evaluateJavascript(script, null)
        } catch (_: Throwable) {
          // Ignore if WebView was detached mid-progress.
        }
      }
    }
  }

  private var keepScreenOnCount = 0

  internal fun setKeepScreenOn(enabled: Boolean) {
    runOnUiThread {
      if (isDestroyed || isFinishing) return@runOnUiThread
      if (enabled) {
        keepScreenOnCount += 1
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
      } else {
        keepScreenOnCount = (keepScreenOnCount - 1).coerceAtLeast(0)
        if (keepScreenOnCount == 0) {
          window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
      }
    }
  }

  override fun onWindowFocusChanged(hasFocus: Boolean) {
    super.onWindowFocusChanged(hasFocus)
    if (hasFocus) {
      applyImmersiveFullscreen()
    }
  }

  private fun applyImmersiveFullscreen() {
    val controller = WindowCompat.getInsetsController(window, window.decorView)
    controller.systemBarsBehavior =
      WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    controller.hide(WindowInsetsCompat.Type.systemBars())
  }
}
"""

SAF_BRIDGE_KT = """package org.unburger.modupdater

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.webkit.JavascriptInterface
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.security.MessageDigest
import java.util.Locale
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

class SafBridge(private val activity: MainActivity) {
  private val ioExecutor = Executors.newFixedThreadPool(4)
  private var multicastLock: WifiManager.MulticastLock? = null

  private data class DocEntry(
    val docId: String,
    val name: String,
    val isDir: Boolean,
    val size: Long = 0L,
    val lastModified: Long = 0L
  )

  private data class WalkedDocFile(
    val relPath: String,
    val docId: String,
    val size: Long,
    val lastModified: Long
  )

  @JavascriptInterface
  fun isAvailable(): Boolean = true

  @JavascriptInterface
  fun getNativeLibDir(): String = activity.applicationInfo.nativeLibraryDir ?: ""

  @JavascriptInterface
  fun openExternalUrl(url: String): String {
    return try {
      if (!url.startsWith("https://") && !url.startsWith("http://")) {
        return JSONObject().apply {
          put("ok", false)
          put("error", "Invalid URL scheme")
        }.toString()
      }
      val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      }
      activity.runOnUiThread {
        activity.startActivity(intent)
      }
      JSONObject().apply { put("ok", true) }.toString()
    } catch (e: Exception) {
      JSONObject().apply {
        put("ok", false)
        put("error", e.message ?: e.javaClass.simpleName)
      }.toString()
    }
  }

  @JavascriptInterface
  fun installApk(apkAbsPath: String): String {
    return try {
      val apkFile = File(apkAbsPath)
      if (!apkFile.isFile) {
        return JSONObject().apply {
          put("ok", false)
          put("error", "APK file not found: $apkAbsPath")
        }.toString()
      }
      val uri = FileProvider.getUriForFile(
        activity,
        "${activity.packageName}.fileprovider",
        apkFile
      )
      val intent = Intent(Intent.ACTION_VIEW).apply {
        setDataAndType(uri, "application/vnd.android.package-archive")
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
      }
      activity.runOnUiThread {
        activity.startActivity(intent)
      }
      JSONObject().apply { put("ok", true) }.toString()
    } catch (e: Exception) {
      JSONObject().apply {
        put("ok", false)
        put("error", e.message ?: e.javaClass.simpleName)
      }.toString()
    }
  }

  internal fun hasAllFilesAccess(): Boolean {
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      Environment.isExternalStorageManager()
    } else {
      ContextCompat.checkSelfPermission(activity, Manifest.permission.WRITE_EXTERNAL_STORAGE) ==
        PackageManager.PERMISSION_GRANTED
    }
  }

  internal fun tryResolveDirectPath(uri: Uri): String? {
    if (!hasAllFilesAccess()) return null
    if (uri.authority != "com.android.externalstorage.documents") return null
    return try {
      val docId = DocumentsContract.getTreeDocumentId(uri)
      val candidate: File? = when {
        docId.startsWith("primary:") -> {
          val rel = docId.removePrefix("primary:").trimStart('/')
          if (rel.isEmpty()) Environment.getExternalStorageDirectory()
          else File(Environment.getExternalStorageDirectory(), rel)
        }
        docId.contains(":") -> {
          val idx = docId.indexOf(':')
          val vol = docId.substring(0, idx)
          val rel = docId.substring(idx + 1).trimStart('/')
          val root = File("/storage/$vol")
          if (rel.isEmpty()) root else File(root, rel)
        }
        else -> null
      }
      if (candidate != null && candidate.isDirectory && candidate.canRead() && candidate.canWrite()) {
        candidate.absolutePath
      } else {
        null
      }
    } catch (_: Exception) {
      null
    }
  }

  internal fun tryResolveDirectFilePath(uri: Uri): String? {
    if (!hasAllFilesAccess()) return null
    return try {
      val docId = DocumentsContract.getDocumentId(uri)
      val candidate: File? = when {
        uri.authority == "com.android.externalstorage.documents" && docId.startsWith("primary:") -> {
          val rel = docId.removePrefix("primary:").trimStart('/')
          File(Environment.getExternalStorageDirectory(), rel)
        }
        uri.authority == "com.android.externalstorage.documents" && docId.contains(":") -> {
          val idx = docId.indexOf(':')
          val vol = docId.substring(0, idx)
          val rel = docId.substring(idx + 1).trimStart('/')
          File(File("/storage/$vol"), rel)
        }
        docId.startsWith("raw:") -> {
          File(docId.removePrefix("raw:"))
        }
        else -> null
      }
      if (candidate != null && candidate.isFile && candidate.canRead()) {
        candidate.absolutePath
      } else {
        null
      }
    } catch (_: Exception) {
      null
    }
  }

  internal fun queryDisplayName(uri: Uri): String {
    try {
      activity.contentResolver.query(
        uri,
        arrayOf(OpenableColumns.DISPLAY_NAME),
        null,
        null,
        null
      )?.use { cursor ->
        if (cursor.moveToFirst()) {
          val name = cursor.getString(0)
          if (!name.isNullOrBlank()) return name
        }
      }
    } catch (_: Exception) {
      // Fallback to URI path segment below.
    }
    return uri.lastPathSegment?.substringAfterLast('/')?.substringAfterLast(':') ?: "rom.bin"
  }

  @JavascriptInterface
  fun getPermissionStatus(): String {
    val notifGranted = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) ==
        PackageManager.PERMISSION_GRANTED
    } else {
      true
    }
    val allFiles = hasAllFilesAccess()
    val persistedCount = try {
      activity.contentResolver.persistedUriPermissions.count { it.isReadPermission && it.isWritePermission }
    } catch (_: Exception) {
      0
    }
    return JSONObject().apply {
      put("sdk_int", Build.VERSION.SDK_INT)
      put("notifications_granted", notifGranted)
      put("all_files_granted", allFiles)
      put("legacy_storage_granted", allFiles)
      put("persisted_folders_count", persistedCount)
    }.toString()
  }

  @JavascriptInterface
  fun requestAllFilesPermission(callbackId: String) {
    if (hasAllFilesAccess()) {
      val res = JSONObject().apply {
        put("ok", true)
        put("granted", true)
      }
      activity.deliverJsCallback(callbackId, res.toString())
      return
    }
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      activity.launchAllFilesAccessSettings(callbackId)
    } else {
      val perms = arrayOf(
        Manifest.permission.READ_EXTERNAL_STORAGE,
        Manifest.permission.WRITE_EXTERNAL_STORAGE
      )
      activity.launchPermissionsRequest(callbackId, perms)
    }
  }

  @JavascriptInterface
  fun requestNotificationPermission(callbackId: String) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
      val res = JSONObject().apply {
        put("ok", true)
        put("granted", true)
      }
      activity.deliverJsCallback(callbackId, res.toString())
      return
    }
    val already = ContextCompat.checkSelfPermission(
      activity,
      Manifest.permission.POST_NOTIFICATIONS
    ) == PackageManager.PERMISSION_GRANTED
    if (already) {
      val res = JSONObject().apply {
        put("ok", true)
        put("granted", true)
      }
      activity.deliverJsCallback(callbackId, res.toString())
      return
    }
    activity.launchPermissionsRequest(callbackId, arrayOf(Manifest.permission.POST_NOTIFICATIONS))
  }

  @JavascriptInterface
  fun requestLegacyStoragePermission(callbackId: String) {
    if (Build.VERSION.SDK_INT > Build.VERSION_CODES.Q) {
      val res = JSONObject().apply {
        put("ok", true)
        put("granted", true)
      }
      activity.deliverJsCallback(callbackId, res.toString())
      return
    }
    val perms = arrayOf(
      Manifest.permission.READ_EXTERNAL_STORAGE,
      Manifest.permission.WRITE_EXTERNAL_STORAGE
    )
    val already = perms.all {
      ContextCompat.checkSelfPermission(activity, it) == PackageManager.PERMISSION_GRANTED
    }
    if (already) {
      val res = JSONObject().apply {
        put("ok", true)
        put("granted", true)
      }
      activity.deliverJsCallback(callbackId, res.toString())
      return
    }
    activity.launchPermissionsRequest(callbackId, perms)
  }

  @JavascriptInterface
  fun configureBackgroundChecks(enabled: Boolean, catalogUrl: String, dbPath: String, locale: String) {
    try {
      val prefs = activity.getSharedPreferences(ModUpdateWorker.PREFS_NAME, Context.MODE_PRIVATE)
      prefs.edit()
        .putBoolean(ModUpdateWorker.KEY_ENABLED, enabled)
        .putString(ModUpdateWorker.KEY_CATALOG_URL, catalogUrl)
        .putString(ModUpdateWorker.KEY_DB_PATH, dbPath)
        .putString(ModUpdateWorker.KEY_LOCALE, locale)
        .apply()

      val wm = WorkManager.getInstance(activity.applicationContext)
      if (enabled && catalogUrl.isNotBlank()) {
        val constraints = Constraints.Builder()
          .setRequiredNetworkType(NetworkType.CONNECTED)
          .build()
        val request = PeriodicWorkRequestBuilder<ModUpdateWorker>(12, TimeUnit.HOURS)
          .setConstraints(constraints)
          .build()
        wm.enqueueUniquePeriodicWork(
          ModUpdateWorker.WORK_NAME,
          ExistingPeriodicWorkPolicy.UPDATE,
          request
        )
      } else {
        wm.cancelUniqueWork(ModUpdateWorker.WORK_NAME)
      }
    } catch (_: Throwable) {
      // Avoid crashing if background scheduling is restricted by OEM policy.
    }
  }

  @JavascriptInterface
  fun pickDirectory(callbackId: String) {
    activity.launchDirectoryPicker(callbackId)
  }

  @JavascriptInterface
  fun pickFile(callbackId: String) {
    activity.launchFilePicker(callbackId)
  }

  @JavascriptInterface
  fun pullDocumentUriToCache(callbackId: String, docUriStr: String, destAbsPath: String) {
    ioExecutor.execute {
      try {
        val docUri = Uri.parse(docUriStr)
        val destFile = File(destAbsPath)
        destFile.parentFile?.mkdirs()
        activity.contentResolver.openInputStream(docUri)?.use { input ->
          FileOutputStream(destFile).use { output ->
            val buf = ByteArray(262144)
            while (true) {
              val n = input.read(buf)
              if (n <= 0) break
              output.write(buf, 0, n)
            }
          }
        } ?: throw IllegalStateException("Cannot open selected file")
        val res = JSONObject().apply {
          put("ok", true)
          put("exists", true)
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (e: Exception) {
        deliverError(callbackId, e)
      }
    }
  }

  @JavascriptInterface
  fun inspectSwitchTree(callbackId: String, treeUriStr: String, expectedTitleIdsJson: String) {
    ioExecutor.execute {
      try {
        val treeUri = Uri.parse(treeUriStr)
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val expected = parseStringList(expectedTitleIdsJson).map { it.uppercase(Locale.US) }.toSet()

        val rootChildren = listChildren(treeUri, rootDocId)
        val childMap = rootChildren.associateBy { it.name.lowercase(Locale.US) }

        val (layout, baseSubPath, scanDirs) = when {
          childMap.containsKey("atmosphere") -> {
            val atm = childMap["atmosphere"]!!
            val contents = findChild(treeUri, atm.docId, "contents")
            Triple("atmosphere_sd", "atmosphere/contents", listOfNotNull(contents?.docId))
          }
          childMap.containsKey("mods") -> {
            val mods = childMap["mods"]!!
            val contents = findChild(treeUri, mods.docId, "contents")
            val games = childMap["games"]
            val ids = listOfNotNull(contents?.docId, games?.docId)
            Triple("ryujinx_family", "mods/contents", ids)
          }
          childMap.containsKey("load") -> {
            val load = childMap["load"]!!
            val nand = childMap["nand"]
            val saveIds = mutableListOf(load.docId)
            if (nand != null) {
              val user = findChild(treeUri, nand.docId, "user")
              val save = user?.let { findChild(treeUri, it.docId, "save") }
              val zeros = save?.let { findChild(treeUri, it.docId, "0000000000000000") }
              if (zeros != null) {
                for (profile in listChildren(treeUri, zeros.docId)) {
                  if (profile.isDir) saveIds.add(profile.docId)
                }
              }
            }
            Triple("yuzu_family", "load", saveIds)
          }
          else -> {
            Triple("direct_mod_root", "", listOf(rootDocId))
          }
        }

        val found = LinkedHashSet<String>()
        for (dirId in scanDirs) {
          for (entry in listChildren(treeUri, dirId)) {
            if (entry.isDir && isTitleId(entry.name)) {
              found.add(entry.name.uppercase(Locale.US))
            }
          }
        }

        val matched = found.filter { expected.contains(it) }
        val res = JSONObject().apply {
          put("ok", true)
          put("layout", layout)
          put("base_subpath", baseSubPath)
          put("all_found_title_ids", JSONArray(found.toList()))
          put("matched_title_ids", JSONArray(matched))
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (e: Exception) {
        deliverError(callbackId, e)
      }
    }
  }

  @JavascriptInterface
  fun checkExpectedFiles(callbackId: String, treeUriStr: String, requiredFilesJson: String) {
    ioExecutor.execute {
      try {
        val treeUri = Uri.parse(treeUriStr)
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val required = parseStringList(requiredFilesJson)
        val missing = mutableListOf<String>()

        for (rel in required) {
          if (resolvePath(treeUri, rootDocId, rel) == null) {
            missing.add(rel)
          }
        }

        val res = JSONObject().apply {
          put("ok", true)
          put("all_present", missing.isEmpty())
          put("missing", JSONArray(missing))
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (e: Exception) {
        deliverError(callbackId, e)
      }
    }
  }

  @JavascriptInterface
  fun syncStagingToTree(
    callbackId: String,
    treeUriStr: String,
    stagingAbsPath: String,
    baseSubPath: String,
    obsoleteRelPathsJson: String
  ) {
    ioExecutor.execute {
      try {
        val treeUri = Uri.parse(treeUriStr)
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val childrenCache = HashMap<String, MutableMap<String, DocEntry>>()
        val dirCache = HashMap<String, String>()

        fun cachedChildren(dirId: String): MutableMap<String, DocEntry> {
          return childrenCache.getOrPut(dirId) {
            val map = HashMap<String, DocEntry>()
            for (entry in listChildren(treeUri, dirId)) {
              map[entry.name.lowercase(Locale.US)] = entry
            }
            map
          }
        }

        fun ensureDirCached(startDocId: String, relPath: String): String {
          val norm = relPath.trim('/')
          if (norm.isEmpty()) return startDocId
          val cacheKey = "$startDocId/$norm"
          dirCache[cacheKey]?.let { return it }

          var currentId = startDocId
          val acc = StringBuilder(startDocId)
          for (part in norm.split('/').filter { it.isNotEmpty() }) {
            acc.append('/').append(part)
            val key = acc.toString()
            val hit = dirCache[key]
            if (hit != null) {
              currentId = hit
              continue
            }
            val map = cachedChildren(currentId)
            val lower = part.lowercase(Locale.US)
            val existing = map[lower]
            currentId = if (existing != null && existing.isDir) {
              existing.docId
            } else {
              val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, currentId)
              val safePart = sanitizeSafSegment(part)
              val createdUri = DocumentsContract.createDocument(
                activity.contentResolver,
                parentUri,
                DocumentsContract.Document.MIME_TYPE_DIR,
                part
              ) ?: DocumentsContract.createDocument(
                activity.contentResolver,
                parentUri,
                DocumentsContract.Document.MIME_TYPE_DIR,
                safePart
              ) ?: throw IllegalStateException("Failed to create directory '$part'")
              val newId = DocumentsContract.getDocumentId(createdUri)
              map[lower] = DocEntry(newId, part, true)
              childrenCache[newId] = HashMap()
              newId
            }
            dirCache[key] = currentId
          }
          return currentId
        }

        fun writeFileCached(parentDocId: String, fileName: String, localFile: File) {
          val map = cachedChildren(parentDocId)
          val lower = fileName.lowercase(Locale.US)
          val existing = map[lower]
          val destUri: Uri = if (existing != null && !existing.isDir) {
            DocumentsContract.buildDocumentUriUsingTree(treeUri, existing.docId)
          } else {
            val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, parentDocId)
            val createdUri = DocumentsContract.createDocument(
              activity.contentResolver,
              parentUri,
              "application/octet-stream",
              fileName
            ) ?: throw IllegalStateException("Failed to create file '$fileName'")
            val newId = DocumentsContract.getDocumentId(createdUri)
            map[lower] = DocEntry(newId, fileName, false)
            createdUri
          }

          val outStream = activity.contentResolver.openOutputStream(destUri, "wt")
            ?: activity.contentResolver.openOutputStream(destUri, "w")
            ?: throw IllegalStateException("Cannot open output stream for '$fileName'")

          outStream.use { output ->
            FileInputStream(localFile).use { input ->
              input.copyTo(output, 262144)
            }
          }
        }

        val targetBaseId = ensureDirCached(rootDocId, baseSubPath)

        val stagingDir = File(stagingAbsPath)
        if (!stagingDir.isDirectory) {
          throw IllegalStateException("Staging directory not found: $stagingAbsPath")
        }

        val allFiles = stagingDir.walkTopDown().filter { it.isFile }.toList()
        val totalFiles = allFiles.size
        val writtenRelPaths = ArrayList<String>(totalFiles)
        val writtenSet = HashSet<String>(totalFiles)

        var lastNotifyMs = 0L
        allFiles.forEachIndexed { idx, file ->
          val rel = file.relativeTo(stagingDir).path.replace('\\\\', '/')
          val parts = rel.split('/').filter { it.isNotEmpty() }
          if (parts.isEmpty()) return@forEachIndexed
          val parentSub = parts.dropLast(1).joinToString("/")
          val fileName = parts.last()
          val parentDirId = ensureDirCached(targetBaseId, parentSub)
          writeFileCached(parentDirId, fileName, file)
          writtenRelPaths.add(rel)
          writtenSet.add(rel)

          val now = System.currentTimeMillis()
          val done = idx + 1
          if (done == 1 || done == totalFiles || now - lastNotifyMs >= 90L) {
            lastNotifyMs = now
            activity.deliverJsProgress(callbackId, done, totalFiles, rel)
          }
        }

        val obsolete = parseStringList(obsoleteRelPathsJson)
        for (oldRel in obsolete) {
          if (!writtenSet.contains(oldRel)) {
            val oldEntry = resolvePath(treeUri, targetBaseId, oldRel)
            if (oldEntry != null && !oldEntry.isDir) {
              val oldUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, oldEntry.docId)
              try {
                DocumentsContract.deleteDocument(activity.contentResolver, oldUri)
              } catch (_: Exception) {
                // Ignore if already absent.
              }
            }
          }
        }

        val res = JSONObject().apply {
          put("ok", true)
          put("files_written", writtenRelPaths.size)
          put("rel_paths", JSONArray(writtenRelPaths))
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (e: Exception) {
        deliverError(callbackId, e)
      }
    }
  }

  @JavascriptInterface
  fun pullFileToCache(
    callbackId: String,
    treeUriStr: String,
    relPath: String,
    destAbsPath: String
  ) {
    ioExecutor.execute {
      try {
        val treeUri = Uri.parse(treeUriStr)
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val entry = resolvePath(treeUri, rootDocId, relPath)
        if (entry == null || entry.isDir) {
          val res = JSONObject().apply {
            put("ok", true)
            put("exists", false)
          }
          activity.deliverJsCallback(callbackId, res.toString())
          return@execute
        }

        val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, entry.docId)
        val destFile = File(destAbsPath)
        destFile.parentFile?.mkdirs()
        activity.contentResolver.openInputStream(docUri)?.use { input ->
          FileOutputStream(destFile).use { output ->
            input.copyTo(output, 65536)
          }
        } ?: throw IllegalStateException("Cannot open input stream for $relPath")

        val res = JSONObject().apply {
          put("ok", true)
          put("exists", true)
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (e: Exception) {
        deliverError(callbackId, e)
      }
    }
  }

  @JavascriptInterface
  fun pushFileFromCache(
    callbackId: String,
    treeUriStr: String,
    relPath: String,
    srcAbsPath: String
  ) {
    ioExecutor.execute {
      try {
        val treeUri = Uri.parse(treeUriStr)
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val srcFile = File(srcAbsPath)
        if (!srcFile.isFile) {
          throw IllegalStateException("Source file missing: $srcAbsPath")
        }
        val parts = relPath.split('/').filter { it.isNotEmpty() }
        val parentSub = parts.dropLast(1).joinToString("/")
        val fileName = parts.last()
        val parentDirId = ensureDirectoryPath(treeUri, rootDocId, parentSub)
        writeLocalFileToDir(treeUri, parentDirId, fileName, srcFile)

        val res = JSONObject().apply {
          put("ok", true)
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (e: Exception) {
        deliverError(callbackId, e)
      }
    }
  }

  @JavascriptInterface
  fun listDiscFiles(callbackId: String, treeUriStr: String, extensionsJson: String) {
    ioExecutor.execute {
      try {
        val treeUri = Uri.parse(treeUriStr)
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val exts = parseStringList(extensionsJson).map { it.lowercase(Locale.US) }
        val files = listChildren(treeUri, rootDocId)
          .filter { !it.isDir && exts.any { ext -> it.name.lowercase(Locale.US).endsWith(ext) } }
          .map { it.name }
          .sorted()
        val res = JSONObject().apply {
          put("ok", true)
          put("files", JSONArray(files))
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (e: Exception) {
        deliverError(callbackId, e)
      }
    }
  }

  @JavascriptInterface
  fun deleteRelPath(callbackId: String, treeUriStr: String, relPath: String) {
    ioExecutor.execute {
      try {
        val treeUri = Uri.parse(treeUriStr)
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val entry = resolvePath(treeUri, rootDocId, relPath)
        var deleted = false
        if (entry != null) {
          val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, entry.docId)
          deleted = DocumentsContract.deleteDocument(activity.contentResolver, docUri)
        }
        val res = JSONObject().apply {
          put("ok", true)
          put("deleted", deleted)
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (e: Exception) {
        deliverError(callbackId, e)
      }
    }
  }

  @JavascriptInterface
  fun setKeepScreenOn(enabled: Boolean) {
    try {
      activity.setKeepScreenOn(enabled)
    } catch (_: Throwable) {
      // Ignore if window is already detached.
    }
  }

  @JavascriptInterface
  fun setLanDiscoveryLock(enabled: Boolean) {
    try {
      if (enabled) {
        if (multicastLock == null) {
          val wm = activity.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
          multicastLock = wm?.createMulticastLock("unburger_lan_sync")?.apply {
            setReferenceCounted(false)
          }
        }
        if (multicastLock?.isHeld == false) {
          multicastLock?.acquire()
        }
      } else {
        if (multicastLock?.isHeld == true) {
          multicastLock?.release()
        }
      }
    } catch (_: Throwable) {
      // Ignore on devices without Wi-Fi multicast lock support.
    }
  }

  @JavascriptInterface
  fun scanSwitchSyncTree(callbackId: String, treeUriStr: String, preferredProfile: String) {
    ioExecutor.execute {
      try {
        val treeUri = Uri.parse(treeUriStr)
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val rootChildren = listChildren(treeUri, rootDocId)
        val childMap = rootChildren.associateBy { it.name.lowercase(Locale.US) }

        val prefClean = preferredProfile.trim().takeIf { isProfileHex(it) }
        val layout = when {
          childMap.containsKey("atmosphere") -> "atmosphere_sd"
          childMap.containsKey("mods") -> "ryujinx_family"
          childMap.containsKey("load") || childMap.containsKey("nand") -> "yuzu_family"
          else -> "direct_mod_root"
        }

        val profilesArr = JSONArray()
        val savesArr = JSONArray()
        val modsArr = JSONArray()
        var defaultProfile = ""

        // Phase 1: enumerate top-level save and mod targets so we can report accurate scan progress.
        val saveJobs = mutableListOf<Pair<DocEntry, DocEntry>>()
        val nandDir = childMap["nand"]
        if (nandDir != null && nandDir.isDir) {
          val userDir = findChild(treeUri, nandDir.docId, "user")
          val saveDir = userDir?.let { findChild(treeUri, it.docId, "save") }
          val zerosDir = saveDir?.let { findChild(treeUri, it.docId, "0000000000000000") }
          if (zerosDir != null && zerosDir.isDir) {
            val profileDirs = listChildren(treeUri, zerosDir.docId)
              .filter { it.isDir && isProfileHex(it.name) }
              .map { p ->
                val tids = listChildren(treeUri, p.docId).filter { it.isDir && isTitleId(it.name) }
                Triple(p, tids.size, tids)
              }
              .sortedWith(compareByDescending<Triple<DocEntry, Int, List<DocEntry>>> { it.second }.thenBy { it.first.name })

            if (profileDirs.isNotEmpty()) {
              defaultProfile = profileDirs.first().first.name
            }

            for ((pEntry, count, _) in profileDirs) {
              profilesArr.put(JSONObject().apply {
                put("profile_id", pEntry.name)
                put("save_count", count)
                put("source_root", treeUriStr)
              })
            }

            val selectedProfiles = if (prefClean != null) {
              profileDirs.filter { it.first.name.equals(prefClean, ignoreCase = true) }
            } else {
              profileDirs
            }
            for ((pEntry, _, tidDirs) in selectedProfiles) {
              for (tidDir in tidDirs) {
                saveJobs.add(Pair(pEntry, tidDir))
              }
            }
          }
        }

        val modBaseInfo: Pair<DocEntry?, Pair<String, Boolean>> = when (layout) {
          "yuzu_family" -> Pair(childMap["load"], Pair("load", true))
          "ryujinx_family" -> {
            val contents = childMap["mods"]?.let { findChild(treeUri, it.docId, "contents") }
            Pair(contents, Pair("mods/contents", true))
          }
          "atmosphere_sd" -> {
            val contents = childMap["atmosphere"]?.let { findChild(treeUri, it.docId, "contents") }
            Pair(contents, Pair("atmosphere/contents", false))
          }
          else -> Pair(DocEntry(rootDocId, "", true), Pair("", true))
        }

        val modBaseEntry = modBaseInfo.first
        val modBasePrefix = modBaseInfo.second.first
        val nestedModFolders = modBaseInfo.second.second
        val modJobs = mutableListOf<Triple<DocEntry, DocEntry?, Pair<String, Boolean>>>()
        if (modBaseEntry != null && modBaseEntry.isDir) {
          for (tidDir in listChildren(treeUri, modBaseEntry.docId)) {
            if (!tidDir.isDir || !isTitleId(tidDir.name)) continue
            val tid = tidDir.name.uppercase(Locale.US)
            if (nestedModFolders) {
              for (modDir in listChildren(treeUri, tidDir.docId)) {
                if (!modDir.isDir || modDir.name.startsWith(".")) continue
                modJobs.add(Triple(tidDir, modDir, Pair(tid, false)))
              }
            } else {
              modJobs.add(Triple(tidDir, null, Pair(tid, false)))
            }
          }
        }
        val disabledModsEntry = childMap[".unburger_disabled_mods"]
        if (disabledModsEntry != null && disabledModsEntry.isDir) {
          for (tidDir in listChildren(treeUri, disabledModsEntry.docId)) {
            if (!tidDir.isDir || !isTitleId(tidDir.name)) continue
            val tid = tidDir.name.uppercase(Locale.US)
            for (modDir in listChildren(treeUri, tidDir.docId)) {
              if (!modDir.isDir || modDir.name.startsWith(".")) continue
              modJobs.add(Triple(tidDir, modDir, Pair(tid, true)))
            }
          }
        }

        val totalWork = saveJobs.size + modJobs.size
        var doneWork = 0
        var lastNotifyMs = 0L
        fun notifyScanProgress(detail: String, force: Boolean = false) {
          val now = System.currentTimeMillis()
          if (force || doneWork == 1 || doneWork == totalWork || now - lastNotifyMs >= 90L) {
            lastNotifyMs = now
            activity.deliverJsProgress(callbackId, doneWork, totalWork, detail)
          }
        }
        if (totalWork > 0) {
          notifyScanProgress("saves", force = true)
        }

        // Phase 2: scan saves with persistent hash cache and per-folder error isolation.
        val seenTids = HashSet<String>()
        val hashPrefs = activity.getSharedPreferences("unburger_sync_save_hashes", Context.MODE_PRIVATE)
        val hashEditor = hashPrefs.edit()
        var hashDirty = false
        for ((pEntry, tidDir) in saveJobs) {
          val tid = tidDir.name.uppercase(Locale.US)
          doneWork += 1
          notifyScanProgress("save:$tid")
          if (seenTids.contains(tid)) continue
          try {
            val walked = walkDocFiles(treeUri, tidDir.docId, "")
            if (walked.isEmpty()) continue
            seenTids.add(tid)
            val sorted = walked.sortedBy { it.relPath.lowercase(Locale.US) }
            var totalBytes = 0L
            var latestMs = tidDir.lastModified
            for (f in sorted) {
              totalBytes += f.size
              if (f.lastModified > latestMs) latestMs = f.lastModified
            }
            val relPath = "nand/user/save/0000000000000000/${pEntry.name}/${tidDir.name}"
            val cacheKey = "v2|$treeUriStr|$relPath|${sorted.size}|$totalBytes|$latestMs"
            val cachedHash = hashPrefs.getString(cacheKey, null)
            val sha256 = if (!cachedHash.isNullOrEmpty()) {
              cachedHash
            } else {
              val computed = if (totalBytes <= 64L * 1024L * 1024L) {
                computeDocFilesContentSha256(treeUri, sorted)
              } else {
                computeDocFilesManifestSha256(sorted)
              }
              hashEditor.putString(cacheKey, computed)
              hashDirty = true
              computed
            }
            savesArr.put(JSONObject().apply {
              put("id", tid)
              put("title_id", tid)
              put("rel_path", relPath)
              put("profile_id", pEntry.name)
              put("size_bytes", totalBytes)
              put("file_count", sorted.size)
              put("last_modified_ms", latestMs)
              put("sha256", sha256)
              put("source_root", treeUriStr)
            })
          } catch (_: Throwable) {
            // Skip unreadable save folder without aborting the rest of the scan.
          }
        }
        if (hashDirty) {
          hashEditor.apply()
        }

        // Phase 3: scan mods (metadata-only manifest digest) with per-folder error isolation.
        val seenModIds = HashSet<String>()
        for ((tidDir, modDir, tidInfo) in modJobs) {
          val tid = tidInfo.first
          val isDisabled = tidInfo.second
          doneWork += 1
          notifyScanProgress(if (modDir != null) "mod:${modDir.name}" else "mod:$tid")
          val modKey = if (modDir != null) "$tid/${modDir.name}".uppercase(Locale.US) else "$tid/LAYEREDFS"
          if (!seenModIds.add(modKey)) continue
          try {
            if (modDir != null) {
              val walked = walkDocFiles(treeUri, modDir.docId, "")
              if (walked.isEmpty()) continue
              val sorted = walked.sortedBy { it.relPath.lowercase(Locale.US) }
              var totalBytes = 0L
              var latestMs = modDir.lastModified
              for (f in sorted) {
                totalBytes += f.size
                if (f.lastModified > latestMs) latestMs = f.lastModified
              }
              val sha256 = computeDocFilesManifestSha256(sorted)
              val relPath = if (isDisabled) {
                ".unburger_disabled_mods/${tidDir.name}/${modDir.name}"
              } else if (modBasePrefix.isEmpty()) {
                "${tidDir.name}/${modDir.name}"
              } else {
                "$modBasePrefix/${tidDir.name}/${modDir.name}"
              }
              modsArr.put(JSONObject().apply {
                put("id", "$tid/${modDir.name}")
                put("title_id", tid)
                put("mod_name", modDir.name)
                put("rel_path", relPath)
                put("size_bytes", totalBytes)
                put("file_count", sorted.size)
                put("last_modified_ms", latestMs)
                put("sha256", sha256)
                put("source_root", treeUriStr)
                put("disabled", isDisabled)
              })
            } else {
              val walked = walkDocFiles(treeUri, tidDir.docId, "")
              if (walked.isEmpty()) continue
              val sorted = walked.sortedBy { it.relPath.lowercase(Locale.US) }
              var totalBytes = 0L
              var latestMs = tidDir.lastModified
              for (f in sorted) {
                totalBytes += f.size
                if (f.lastModified > latestMs) latestMs = f.lastModified
              }
              val sha256 = computeDocFilesManifestSha256(sorted)
              val relPath = if (modBasePrefix.isEmpty()) tidDir.name else "$modBasePrefix/${tidDir.name}"
              modsArr.put(JSONObject().apply {
                put("id", "$tid/LayeredFS")
                put("title_id", tid)
                put("mod_name", "LayeredFS")
                put("rel_path", relPath)
                put("size_bytes", totalBytes)
                put("file_count", sorted.size)
                put("last_modified_ms", latestMs)
                put("sha256", sha256)
                put("source_root", treeUriStr)
                put("disabled", false)
              })
            }
          } catch (_: Throwable) {
            // Skip unreadable mod folder without aborting the rest of the scan.
          }
        }

        val res = JSONObject().apply {
          put("ok", true)
          put("layout", layout)
          put("default_profile", defaultProfile)
          put("profiles", profilesArr)
          put("saves", savesArr)
          put("mods", modsArr)
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (t: Throwable) {
        val msg = t.message ?: t.javaClass.simpleName
        val err = JSONObject().apply {
          put("ok", false)
          put("error", msg)
        }
        activity.deliverJsCallback(callbackId, err.toString())
      }
    }
  }

  @JavascriptInterface
  fun exportTreeSubdirToCache(
    callbackId: String,
    treeUriStr: String,
    relSubPath: String,
    destAbsDir: String
  ) {
    ioExecutor.execute {
      try {
        val treeUri = Uri.parse(treeUriStr)
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val entry = resolvePath(treeUri, rootDocId, relSubPath)
        if (entry == null || !entry.isDir) {
          val res = JSONObject().apply {
            put("ok", true)
            put("exists", false)
            put("files_copied", 0)
          }
          activity.deliverJsCallback(callbackId, res.toString())
          return@execute
        }

        val destRoot = File(destAbsDir)
        if (destRoot.exists()) destRoot.deleteRecursively()
        destRoot.mkdirs()

        val files = walkDocFiles(treeUri, entry.docId, "")
        val totalFiles = files.size
        val buf = ByteArray(262144)
        var copied = 0
        var lastNotifyMs = 0L
        for (f in files) {
          val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, f.docId)
          val outFile = File(destRoot, f.relPath)
          outFile.parentFile?.mkdirs()
          activity.contentResolver.openInputStream(docUri)?.use { input ->
            FileOutputStream(outFile).use { output ->
              while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                output.write(buf, 0, n)
              }
            }
          } ?: throw IllegalStateException("Cannot read SAF file '${f.relPath}'")
          copied += 1
          val now = System.currentTimeMillis()
          if (copied == 1 || copied == totalFiles || now - lastNotifyMs >= 90L) {
            lastNotifyMs = now
            activity.deliverJsProgress(callbackId, copied, totalFiles, f.relPath)
          }
        }

        val res = JSONObject().apply {
          put("ok", true)
          put("exists", true)
          put("files_copied", copied)
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (e: Exception) {
        deliverError(callbackId, e)
      }
    }
  }

  @JavascriptInterface
  fun replaceTreeSubdirFromStaging(
    callbackId: String,
    treeUriStr: String,
    relSubPath: String,
    stagingAbsDir: String
  ) {
    ioExecutor.execute {
      try {
        val treeUri = Uri.parse(treeUriStr)
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val childrenCache = HashMap<String, MutableMap<String, DocEntry>>()
        val dirCache = HashMap<String, String>()

        fun cachedChildren(dirId: String): MutableMap<String, DocEntry> {
          return childrenCache.getOrPut(dirId) {
            val map = HashMap<String, DocEntry>()
            for (entry in listChildren(treeUri, dirId)) {
              map[entry.name.lowercase(Locale.US)] = entry
            }
            map
          }
        }

        fun ensureDirCached(startDocId: String, relPath: String): String {
          val norm = relPath.trim('/')
          if (norm.isEmpty()) return startDocId
          val cacheKey = "$startDocId/$norm"
          dirCache[cacheKey]?.let { return it }
          var currentId = startDocId
          val acc = StringBuilder(startDocId)
          for (part in norm.split('/').filter { it.isNotEmpty() }) {
            acc.append('/').append(part)
            val key = acc.toString()
            val hit = dirCache[key]
            if (hit != null) {
              currentId = hit
              continue
            }
            val map = cachedChildren(currentId)
            val lower = part.lowercase(Locale.US)
            val existing = map[lower]
            currentId = if (existing != null && existing.isDir) {
              existing.docId
            } else {
              val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, currentId)
              val safePart = sanitizeSafSegment(part)
              val createdUri = DocumentsContract.createDocument(
                activity.contentResolver,
                parentUri,
                DocumentsContract.Document.MIME_TYPE_DIR,
                part
              ) ?: DocumentsContract.createDocument(
                activity.contentResolver,
                parentUri,
                DocumentsContract.Document.MIME_TYPE_DIR,
                safePart
              ) ?: throw IllegalStateException("Failed to create directory '$part'")
              val newId = DocumentsContract.getDocumentId(createdUri)
              map[lower] = DocEntry(newId, part, true)
              childrenCache[newId] = HashMap()
              newId
            }
            dirCache[key] = currentId
          }
          return currentId
        }

        val targetBaseId = ensureDirCached(rootDocId, relSubPath)
        val existingBefore = walkDocFiles(treeUri, targetBaseId, "")

        val stagingDir = File(stagingAbsDir)
        if (!stagingDir.isDirectory) {
          throw IllegalStateException("Staging directory not found: $stagingAbsDir")
        }
        val allFiles = stagingDir.walkTopDown().filter { it.isFile }.toList()
        val totalFiles = allFiles.size
        val writtenLower = HashSet<String>(totalFiles)
        val buf = ByteArray(262144)

        var lastNotifyMs = 0L
        allFiles.forEachIndexed { idx, file ->
          val rel = file.relativeTo(stagingDir).path.replace('\\\\', '/')
          val parts = rel.split('/').filter { it.isNotEmpty() }
          if (parts.isEmpty()) return@forEachIndexed
          val parentSub = parts.dropLast(1).joinToString("/")
          val fileName = parts.last()
          val parentDirId = ensureDirCached(targetBaseId, parentSub)

          val map = cachedChildren(parentDirId)
          val lowerName = fileName.lowercase(Locale.US)
          val existing = map[lowerName]
          val outStream = if (existing != null && !existing.isDir) {
            val existingUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, existing.docId)
            val truncated = try {
              activity.contentResolver.openOutputStream(existingUri, "wt")
            } catch (_: Exception) {
              null
            }
            if (truncated != null) {
              truncated
            } else {
              // Provider rejected "wt" truncate mode; delete and recreate cleanly so no stale tail bytes remain.
              try {
                DocumentsContract.deleteDocument(activity.contentResolver, existingUri)
              } catch (_: Exception) {
                // Ignore if provider prevents delete; fallback write below will still attempt overwrite.
              }
              val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, parentDirId)
              val createdUri = createSafFileExact(parentUri, fileName)
              if (createdUri != null) {
                val newId = DocumentsContract.getDocumentId(createdUri)
                map[lowerName] = DocEntry(newId, fileName, false)
                openSafOutputStreamSafe(createdUri)
              } else {
                openSafOutputStreamSafe(existingUri)
              }
            }
          } else {
            val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, parentDirId)
            val createdUri = createSafFileExact(parentUri, fileName)
              ?: throw IllegalStateException("Failed to create file '$fileName'")
            val newId = DocumentsContract.getDocumentId(createdUri)
            map[lowerName] = DocEntry(newId, fileName, false)
            openSafOutputStreamSafe(createdUri)
          } ?: throw IllegalStateException("Cannot open output stream for '$fileName'")

          outStream.use { output ->
            FileInputStream(file).use { input ->
              while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                output.write(buf, 0, n)
              }
            }
          }

          writtenLower.add(rel.lowercase(Locale.US))
          val now = System.currentTimeMillis()
          val done = idx + 1
          if (done == 1 || done == totalFiles || now - lastNotifyMs >= 90L) {
            lastNotifyMs = now
            activity.deliverJsProgress(callbackId, done, totalFiles, rel)
          }
        }

        // Prune stale files inside the replaced save/mod folder.
        for (old in existingBefore) {
          if (!writtenLower.contains(old.relPath.lowercase(Locale.US))) {
            try {
              val oldUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, old.docId)
              DocumentsContract.deleteDocument(activity.contentResolver, oldUri)
            } catch (_: Exception) {
              // Ignore if already deleted.
            }
          }
        }

        val res = JSONObject().apply {
          put("ok", true)
          put("files_written", allFiles.size)
        }
        activity.deliverJsCallback(callbackId, res.toString())
      } catch (e: Exception) {
        deliverError(callbackId, e)
      }
    }
  }

  internal fun describeTreeUri(uri: Uri): String {
    return try {
      val docId = DocumentsContract.getTreeDocumentId(uri)
      val host = uri.authority ?: "storage"
      val shortHost = host.removeSuffix(".user").substringAfterLast('.')
      "$shortHost: $docId"
    } catch (_: Exception) {
      uri.toString()
    }
  }

  private fun listChildren(treeUri: Uri, parentDocId: String): List<DocEntry> {
    val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
    val projection = arrayOf(
      DocumentsContract.Document.COLUMN_DOCUMENT_ID,
      DocumentsContract.Document.COLUMN_DISPLAY_NAME,
      DocumentsContract.Document.COLUMN_MIME_TYPE,
      DocumentsContract.Document.COLUMN_SIZE,
      DocumentsContract.Document.COLUMN_LAST_MODIFIED
    )
    val out = mutableListOf<DocEntry>()
    activity.contentResolver.query(childrenUri, projection, null, null, null)?.use { c ->
      while (c.moveToNext()) {
        val id = c.getString(0) ?: continue
        val name = c.getString(1) ?: continue
        val mime = c.getString(2) ?: ""
        val size = if (c.isNull(3)) 0L else c.getLong(3)
        val mtime = if (c.isNull(4)) 0L else c.getLong(4)
        out.add(DocEntry(id, name, mime == DocumentsContract.Document.MIME_TYPE_DIR, size, mtime))
      }
    }
    return out
  }

  private fun createSafFileExact(parentUri: Uri, fileName: String): Uri? {
    // Extensionless Switch save files (e.g. 'progress', 'system') get a '.bin' suffix under
    // ExternalStorageProvider if created with 'application/octet-stream'. Try an unmapped MIME type first.
    val mimeCandidates = if (!fileName.contains('.')) {
      listOf("application/x-unburger-raw", "application/octet-stream")
    } else {
      listOf("application/octet-stream")
    }
    for (mime in mimeCandidates) {
      val created = try {
        DocumentsContract.createDocument(activity.contentResolver, parentUri, mime, fileName)
      } catch (_: Exception) {
        null
      }
      if (created != null) return created
    }
    return null
  }

  private fun openSafOutputStreamSafe(uri: Uri): java.io.OutputStream? {
    for (mode in listOf("wt", "w", "rw")) {
      val stream = try {
        activity.contentResolver.openOutputStream(uri, mode)
      } catch (_: Exception) {
        null
      }
      if (stream != null) return stream
    }
    return null
  }

  private fun sanitizeSafSegment(name: String): String {
    val sb = StringBuilder(name.length)
    for (ch in name) {
      if (ch == ':' || ch == '*' || ch == '?' || ch == '<' || ch == '>' || ch == '|' || ch.code == 34 || ch.code == 92) {
        sb.append('_')
      } else {
        sb.append(ch)
      }
    }
    return sb.toString()
  }

  private fun isIgnoredJunkFile(name: String): Boolean {
    val lower = name.lowercase(Locale.US)
    return lower == ".ds_store" || lower == "thumbs.db" || lower == "desktop.ini" || lower == ".nomedia"
  }

  private fun walkDocFiles(treeUri: Uri, dirDocId: String, prefix: String): List<WalkedDocFile> {
    val out = mutableListOf<WalkedDocFile>()
    for (entry in listChildren(treeUri, dirDocId)) {
      val rel = if (prefix.isEmpty()) entry.name else "$prefix/${entry.name}"
      if (entry.isDir) {
        out.addAll(walkDocFiles(treeUri, entry.docId, rel))
      } else if (!isIgnoredJunkFile(entry.name)) {
        out.add(WalkedDocFile(rel, entry.docId, entry.size, entry.lastModified))
      }
    }
    return out
  }

  private fun computeDocFilesContentSha256(treeUri: Uri, files: List<WalkedDocFile>): String {
    val digest = MessageDigest.getInstance("SHA-256")
    val buf = ByteArray(262144)
    val zero = byteArrayOf(0)
    val nl = byteArrayOf(10)
    for (f in files) {
      digest.update(f.relPath.lowercase(Locale.US).toByteArray(Charsets.UTF_8))
      digest.update(zero)
      val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, f.docId)
      activity.contentResolver.openInputStream(docUri)?.use { input ->
        while (true) {
          val n = input.read(buf)
          if (n <= 0) break
          digest.update(buf, 0, n)
        }
      }
      digest.update(nl)
    }
    return digest.digest().joinToString("") { "%02x".format(it) }
  }

  private fun computeDocFilesManifestSha256(files: List<WalkedDocFile>): String {
    val digest = MessageDigest.getInstance("SHA-256")
    val zero = byteArrayOf(0)
    val nl = byteArrayOf(10)
    digest.update("manifest:v1".toByteArray(Charsets.UTF_8))
    digest.update(nl)
    for (f in files) {
      digest.update(f.relPath.lowercase(Locale.US).toByteArray(Charsets.UTF_8))
      digest.update(zero)
      digest.update(f.size.toString().toByteArray(Charsets.UTF_8))
      digest.update(nl)
    }
    return digest.digest().joinToString("") { "%02x".format(it) }
  }

  private fun isProfileHex(name: String): Boolean {
    return name.length == 32 && name.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }
  }

  private fun findChild(treeUri: Uri, parentDocId: String, name: String): DocEntry? {
    val children = listChildren(treeUri, parentDocId)
    return children.firstOrNull { it.name == name }
      ?: children.firstOrNull { it.name.equals(name, ignoreCase = true) }
  }

  private fun resolvePath(treeUri: Uri, startDocId: String, relPath: String): DocEntry? {
    val parts = relPath.split('/').filter { it.isNotEmpty() }
    if (parts.isEmpty()) return DocEntry(startDocId, "", true)
    var currentId = startDocId
    var currentEntry: DocEntry? = null
    for (part in parts) {
      val child = findChild(treeUri, currentId, part) ?: return null
      currentId = child.docId
      currentEntry = child
    }
    return currentEntry
  }

  private fun ensureDirectoryPath(treeUri: Uri, startDocId: String, relPath: String): String {
    val parts = relPath.split('/').filter { it.isNotEmpty() }
    var currentId = startDocId
    for (part in parts) {
      val existing = findChild(treeUri, currentId, part)
      currentId = if (existing != null && existing.isDir) {
        existing.docId
      } else {
        val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, currentId)
        val createdUri = DocumentsContract.createDocument(
          activity.contentResolver,
          parentUri,
          DocumentsContract.Document.MIME_TYPE_DIR,
          part
        ) ?: throw IllegalStateException("Failed to create directory '$part'")
        DocumentsContract.getDocumentId(createdUri)
      }
    }
    return currentId
  }

  private fun writeLocalFileToDir(treeUri: Uri, parentDocId: String, fileName: String, localFile: File) {
    val existing = findChild(treeUri, parentDocId, fileName)
    val destUri: Uri = if (existing != null && !existing.isDir) {
      DocumentsContract.buildDocumentUriUsingTree(treeUri, existing.docId)
    } else {
      val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, parentDocId)
      DocumentsContract.createDocument(
        activity.contentResolver,
        parentUri,
        "application/octet-stream",
        fileName
      ) ?: throw IllegalStateException("Failed to create file '$fileName'")
    }

    val outStream = activity.contentResolver.openOutputStream(destUri, "wt")
      ?: activity.contentResolver.openOutputStream(destUri, "w")
      ?: throw IllegalStateException("Cannot open output stream for '$fileName'")

    outStream.use { output ->
      FileInputStream(localFile).use { input ->
        input.copyTo(output, 65536)
      }
    }
  }

  private fun isTitleId(name: String): Boolean {
    return name.length == 16 && name.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }
  }

  private fun parseStringList(json: String): List<String> {
    val arr = JSONArray(json)
    val out = mutableListOf<String>()
    for (i in 0 until arr.length()) {
      out.add(arr.getString(i))
    }
    return out
  }

  private fun deliverError(callbackId: String, e: Exception) {
    val res = JSONObject().apply {
      put("ok", false)
      put("error", e.message ?: e.javaClass.simpleName)
    }
    activity.deliverJsCallback(callbackId, res.toString())
  }
}
"""

UPDATE_WORKER_KT = """package org.unburger.modupdater

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.database.sqlite.SQLiteDatabase
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.work.Worker
import androidx.work.WorkerParameters
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL

class ModUpdateWorker(
  appContext: Context,
  workerParams: WorkerParameters
) : Worker(appContext, workerParams) {

  companion object {
    const val PREFS_NAME = "unburger_bg_updates"
    const val WORK_NAME = "unburger_mod_update_check"
    const val CHANNEL_ID = "unburger_mod_updates"
    const val KEY_ENABLED = "enabled"
    const val KEY_CATALOG_URL = "catalog_url"
    const val KEY_DB_PATH = "db_path"
    const val KEY_LOCALE = "locale"
    const val KEY_ETAG = "etag"
    const val KEY_LAST_SIG = "last_notified_sig"
  }

  override fun doWork(): Result {
    val prefs = applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    if (!prefs.getBoolean(KEY_ENABLED, true)) {
      return Result.success()
    }
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      val granted = ContextCompat.checkSelfPermission(
        applicationContext,
        Manifest.permission.POST_NOTIFICATIONS
      ) == PackageManager.PERMISSION_GRANTED
      if (!granted) return Result.success()
    }

    val catalogUrl = prefs.getString(KEY_CATALOG_URL, "")?.trim().orEmpty()
    val dbPath = prefs.getString(KEY_DB_PATH, "")?.trim().orEmpty()
    val locale = prefs.getString(KEY_LOCALE, "pl") ?: "pl"
    if (catalogUrl.isEmpty() || dbPath.isEmpty() || !File(dbPath).isFile) {
      return Result.success()
    }

    val installed = readInstalledGames(dbPath)
    if (installed.isEmpty()) {
      return Result.success()
    }

    return try {
      val conn = (URL(catalogUrl).openConnection() as HttpURLConnection).apply {
        connectTimeout = 15000
        readTimeout = 20000
        setRequestProperty("User-Agent", "UnburgerModUpdater/0.1")
        val etag = prefs.getString(KEY_ETAG, null)
        if (!etag.isNullOrBlank()) {
          setRequestProperty("If-None-Match", etag)
        }
      }

      val code = conn.responseCode
      if (code == HttpURLConnection.HTTP_NOT_MODIFIED) {
        conn.disconnect()
        return Result.success()
      }
      if (code !in 200..299) {
        conn.disconnect()
        return Result.retry()
      }

      val body = conn.inputStream.bufferedReader().use { it.readText() }
      val newEtag = conn.getHeaderField("ETag")
      conn.disconnect()

      val root = JSONObject(body)
      val games = root.optJSONArray("games") ?: return Result.success()
      val updates = mutableListOf<Pair<String, String>>()

      for (i in 0 until games.length()) {
        val g = games.getJSONObject(i)
        val gid = g.optString("id")
        val title = g.optString("title", gid)
        val latestTag = g.optJSONObject("latest_release")?.optString("tag").orEmpty()
        if (gid.isEmpty() || latestTag.isEmpty()) continue

        val inst = installed[gid] ?: continue
        val hasNewer = inst.any { (instTag, ignoredTag) ->
          instTag != latestTag && ignoredTag != latestTag
        }
        if (hasNewer) {
          updates.add(title to latestTag)
        }
      }

      val editor = prefs.edit()
      if (!newEtag.isNullOrBlank()) {
        editor.putString(KEY_ETAG, newEtag)
      }

      if (updates.isNotEmpty()) {
        val sig = updates.sortedBy { it.first }.joinToString("|") { "${it.first}:${it.second}" }
        val prevSig = prefs.getString(KEY_LAST_SIG, "")
        if (sig != prevSig) {
          postNotification(updates, locale)
          editor.putString(KEY_LAST_SIG, sig)
        }
      }
      editor.apply()
      Result.success()
    } catch (_: Exception) {
      Result.retry()
    }
  }

  private fun readInstalledGames(dbPath: String): Map<String, List<Pair<String, String?>>> {
    val map = mutableMapOf<String, MutableList<Pair<String, String?>>>()
    try {
      SQLiteDatabase.openDatabase(dbPath, null, SQLiteDatabase.OPEN_READONLY).use { db ->
        db.rawQuery(
          "SELECT game_id, installed_tag, ignored_tag FROM installations WHERE status = 'installed'",
          null
        ).use { c ->
          while (c.moveToNext()) {
            val gid = c.getString(0) ?: continue
            val tag = c.getString(1) ?: ""
            val ignored = if (c.isNull(2)) null else c.getString(2)
            map.getOrPut(gid) { mutableListOf() }.add(tag to ignored)
          }
        }
      }
    } catch (_: Exception) {
      // Ignore if DB not initialized yet.
    }
    return map
  }

  private fun postNotification(updates: List<Pair<String, String>>, locale: String) {
    val isPl = locale.startsWith("pl")
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      val nm = applicationContext.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
      val ch = NotificationChannel(
        CHANNEL_ID,
        if (isPl) "Aktualizacje modów" else "Mod updates",
        NotificationManager.IMPORTANCE_DEFAULT
      )
      nm.createNotificationChannel(ch)
    }

    val intent = Intent(applicationContext, MainActivity::class.java).apply {
      flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
    }
    val pi = PendingIntent.getActivity(
      applicationContext,
      1001,
      intent,
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
    )

    val title = if (isPl) {
      "Dostępne aktualizacje modów (${updates.size})"
    } else {
      "Mod updates available (${updates.size})"
    }
    val summary = updates.take(3).joinToString(", ") { "${it.first} (${it.second})" }

    val notif = NotificationCompat.Builder(applicationContext, CHANNEL_ID)
      .setSmallIcon(android.R.drawable.stat_sys_download_done)
      .setContentTitle(title)
      .setContentText(summary)
      .setStyle(NotificationCompat.BigTextStyle().bigText(summary))
      .setAutoCancel(true)
      .setContentIntent(pi)
      .build()

    NotificationManagerCompat.from(applicationContext).notify(2001, notif)
  }
}
"""

THEMES_XML = """<resources xmlns:tools="http://schemas.android.com/tools">
    <style name="Theme.unburger_mod_updater" parent="Theme.Material3.DayNight.NoActionBar">
        <item name="android:windowBackground">#13151B</item>
        <item name="android:statusBarColor">#13151B</item>
        <item name="android:navigationBarColor">#13151B</item>
        <item name="android:windowFullscreen">true</item>
    </style>
</resources>
"""

PROGUARD_MARKER = "# unburger-saf-keep"
PROGUARD_RULES = f"""
{PROGUARD_MARKER}
-keepattributes JavascriptInterface
-keepclassmembers class org.unburger.modupdater.SafBridge {{
    public *;
}}
-keep class org.unburger.modupdater.ModUpdateWorker {{
    public *;
}}
-keep class androidx.work.** {{ *; }}
"""


def patch_gradle() -> int:
    if not GRADLE_FILE.is_file():
        print(f"Android Gradle file not found: {GRADLE_FILE}", file=sys.stderr)
        return 1
    if not PROPS_FILE.is_file():
        print(f"Keystore properties not found: {PROPS_FILE}", file=sys.stderr)
        return 1

    text = GRADLE_FILE.read_text(encoding="utf-8")
    changed = False
    if SIGNING_MARKER not in text:
        android_anchor = "\nandroid {"
        if android_anchor not in text:
            print("Expected 'android {' block not found in build.gradle.kts", file=sys.stderr)
            return 1
        text = text.replace(android_anchor, "\n" + SIGNING_LOADER + android_anchor, 1)

        bt_anchor = "    buildTypes {"
        if bt_anchor not in text:
            print("Expected 'buildTypes {' block not found in build.gradle.kts", file=sys.stderr)
            return 1
        text = text.replace(bt_anchor, SIGNING_CONFIG_BLOCK + "\n" + bt_anchor, 1)

        rel_anchor = '        getByName("release") {'
        if rel_anchor in text:
            hardening = (
                '        getByName("release") {\n'
                '            isDebuggable = false\n'
                '            isShrinkResources = true\n'
                '            signingConfig = signingConfigs.getByName("release")\n'
            )
            text = text.replace(rel_anchor, hardening, 1)
        changed = True

    if "useLegacyPackaging = true" not in text:
        bf_anchor = "    buildFeatures {"
        if bf_anchor in text:
            pkg_block = (
                "    packaging {\n"
                "        jniLibs {\n"
                "            useLegacyPackaging = true\n"
                "        }\n"
                "    }\n"
            )
            text = text.replace(bf_anchor, pkg_block + bf_anchor, 1)
            changed = True

    if "work-runtime-ktx" not in text:
        dep_anchor = "dependencies {"
        if dep_anchor in text:
            text = text.replace(dep_anchor, dep_anchor + "\n" + WORKMANAGER_DEP, 1)
            changed = True

    if changed:
        GRADLE_FILE.write_text(text, encoding="utf-8")
        print("Configured Android release signing, hardening, and WorkManager.")
    else:
        print("Android Gradle already configured.")

    return 0


def patch_manifest() -> int:
    if not MANIFEST_FILE.is_file():
        return 0
    text = MANIFEST_FILE.read_text(encoding="utf-8")
    changed = False
    needed = [
        '    <uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />',
        '    <uses-permission android:name="android.permission.ACCESS_WIFI_STATE" />',
        '    <uses-permission android:name="android.permission.CHANGE_WIFI_MULTICAST_STATE" />',
        '    <uses-permission android:name="android.permission.POST_NOTIFICATIONS" />',
        '    <uses-permission android:name="android.permission.MANAGE_EXTERNAL_STORAGE" />',
        '    <uses-permission android:name="android.permission.REQUEST_INSTALL_PACKAGES" />',
        '    <uses-permission android:name="android.permission.READ_EXTERNAL_STORAGE" android:maxSdkVersion="32" />',
        '    <uses-permission android:name="android.permission.WRITE_EXTERNAL_STORAGE" android:maxSdkVersion="29" />',
    ]
    missing = [line for line in needed if line.strip() not in text]
    if missing:
        anchor = '    <uses-permission android:name="android.permission.INTERNET" />'
        if anchor in text:
            text = text.replace(anchor, anchor + "\n" + "\n".join(missing), 1)
            changed = True
    if 'android:extractNativeLibs="true"' in text:
        text = text.replace('\n        android:extractNativeLibs="true"', '')
        changed = True
    if changed:
        MANIFEST_FILE.write_text(text, encoding="utf-8")
        print("Configured Android permissions.")
    return 0


def patch_android_sources() -> int:
    if JAVA_PKG_DIR.is_dir():
        MAIN_ACTIVITY_FILE.write_text(MAIN_ACTIVITY_KT, encoding="utf-8")
        SAF_BRIDGE_FILE.write_text(SAF_BRIDGE_KT, encoding="utf-8")
        UPDATE_WORKER_FILE.write_text(UPDATE_WORKER_KT, encoding="utf-8")
        print("Configured MainActivity, SafBridge, and ModUpdateWorker.")
    if THEMES_FILE.is_file():
        THEMES_FILE.write_text(THEMES_XML, encoding="utf-8")
        print("Configured Android fullscreen dark theme.")
    if PROGUARD_FILE.is_file():
        pg = PROGUARD_FILE.read_text(encoding="utf-8")
        if PROGUARD_MARKER not in pg:
            PROGUARD_FILE.write_text(pg.rstrip() + "\n" + PROGUARD_RULES, encoding="utf-8")
        elif "androidx.work.**" not in pg:
            pg = pg.rstrip() + "\n-keep class androidx.work.** { *; }\n"
            PROGUARD_FILE.write_text(pg, encoding="utf-8")
        print("Configured ProGuard keep rules.")
    return 0


def main() -> int:
    rc = patch_gradle()
    if rc != 0:
        return rc
    rc = patch_manifest()
    if rc != 0:
        return rc
    return patch_android_sources()


if __name__ == "__main__":
    sys.exit(main())
