package gitstat.phone

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.core.content.edit
import gitstat.core.Snapshot
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * What the app keeps on the phone: the GitHub token (encrypted with a key that never leaves
 * the Android Keystore), a few settings, and the last snapshot so the app and widget show
 * something at once. Backups are off in the manifest, so none of it leaves the phone.
 */
class Store(context: Context) {
    private val app = context.applicationContext
    private val prefs = app.getSharedPreferences("gitstat", Context.MODE_PRIVATE)
    private val snapshotFile = File(app.filesDir, "snapshot.json")
    private val localFile = File(app.filesDir, "local.json")

    var token: String?
        get() = prefs.getString(KEY_TOKEN, null)?.let { Vault.open(it) }
        set(value) {
            prefs.edit {
                if (value == null) remove(KEY_TOKEN) else putString(KEY_TOKEN, Vault.seal(value))
            }
        }

    /** Notify when a repo turns red. */
    var notify: Boolean
        get() = prefs.getBoolean(KEY_NOTIFY, true)
        set(value) = prefs.edit { putBoolean(KEY_NOTIFY, value) }

    /** Which kinds of news are told, as the PC's notification switches; kept by name. */
    var newsOn: Set<gitstat.core.NewsKind>
        get() = prefs.getStringSet(KEY_NEWS, null)?.let { named(it, gitstat.core.NewsKind.entries) }
            ?: gitstat.core.NewsKind.entries.filter { it.onByDefault }.toSet()
        set(value) = prefs.edit { putStringSet(KEY_NEWS, value.map { it.name }.toSet()) }

    /** Repos hidden from every view, by slug, as the PC's "Hide this repo" adds them to `ignore`. */
    var hidden: Set<String>
        get() = prefs.getStringSet(KEY_HIDDEN, null)?.toSet() ?: emptySet()
        set(value) = prefs.edit { putStringSet(KEY_HIDDEN, value) }

    /** The horizontal view (a row per repo) instead of one repo per screen. */
    var rows: Boolean
        get() = prefs.getBoolean(KEY_ROWS, false)
        set(value) = prefs.edit { putBoolean(KEY_ROWS, value) }

    /** The to-do kinds unticked in the to-do list's filter; kept by name. */
    var todoHidden: Set<TodoKind>
        get() = prefs.getStringSet(KEY_TODO_HIDDEN, null)?.let { named(it, TodoKind.entries) } ?: emptySet()
        set(value) = prefs.edit { putStringSet(KEY_TODO_HIDDEN, value.map { it.name }.toSet()) }

    /** The folder whose repos the phone watches, as the PC's `path`. */
    var localRoot: String
        get() = prefs.getString(KEY_LOCAL_ROOT, null) ?: DEFAULT_LOCAL_ROOT
        set(value) = prefs.edit { putString(KEY_LOCAL_ROOT, value.trim().trimEnd('/')) }

    /** The repos on the phone as last read. */
    fun local(): List<gitstat.core.LocalStatus> = try {
        if (localFile.exists()) LOCAL_JSON.decodeFromString(localFile.readText()) else emptyList()
    } catch (e: Exception) {
        emptyList()
    }

    fun saveLocal(statuses: List<gitstat.core.LocalStatus>) {
        val tmp = File(app.filesDir, "local.json.tmp")
        tmp.writeText(LOCAL_JSON.encodeToString(statuses))
        tmp.renameTo(localFile)
    }

    /** Why the last refresh failed, or null when it worked. */
    var problem: String?
        get() = prefs.getString(KEY_PROBLEM, null)
        set(value) = prefs.edit { putString(KEY_PROBLEM, value) }

    fun snapshot(): Snapshot? = try {
        if (snapshotFile.exists()) Snapshot.fromJson(snapshotFile.readText()) else null
    } catch (e: Exception) {
        null
    }

    fun save(snapshot: Snapshot) {
        val tmp = File(app.filesDir, "snapshot.json.tmp")
        tmp.writeText(snapshot.toJson())
        tmp.renameTo(snapshotFile)
    }

    fun forget() {
        token = null
        problem = null
        snapshotFile.delete()
    }

    private companion object {
        const val KEY_TOKEN = "token"
        const val KEY_NOTIFY = "notify"
        const val KEY_PROBLEM = "problem"
        const val KEY_ROWS = "rows"
        const val KEY_NEWS = "news"
        const val KEY_HIDDEN = "hidden"
        const val KEY_TODO_HIDDEN = "todo_hidden"
        const val KEY_LOCAL_ROOT = "local_root"
        const val DEFAULT_LOCAL_ROOT = "/storage/emulated/0/dev"
        val LOCAL_JSON = kotlinx.serialization.json.Json { ignoreUnknownKeys = true }
    }
}

/** The entries of [all] named in [names]; a name none has any more is dropped. */
private fun <E : Enum<E>> named(names: Set<String>, all: List<E>): Set<E> = all.filter { it.name in names }.toSet()

/** AES-GCM with a key kept in the Android Keystore. */
private object Vault {
    private const val ALIAS = "gitstat-token"
    private const val TRANSFORM = "AES/GCM/NoPadding"

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .build(),
        )
        return gen.generateKey()
    }

    fun seal(text: String): String {
        val c = Cipher.getInstance(TRANSFORM)
        c.init(Cipher.ENCRYPT_MODE, key())
        val sealed = c.doFinal(text.toByteArray())
        return b64(c.iv) + ":" + b64(sealed)
    }

    /** The token, or null when it can't be opened (such as after the key was reset). */
    fun open(stored: String): String? = try {
        val (iv, sealed) = stored.split(':', limit = 2)
        val c = Cipher.getInstance(TRANSFORM)
        c.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, unb64(iv)))
        String(c.doFinal(unb64(sealed)))
    } catch (e: Exception) {
        null
    }

    private fun b64(b: ByteArray) = Base64.encodeToString(b, Base64.NO_WRAP)
    private fun unb64(s: String) = Base64.decode(s, Base64.NO_WRAP)
}
