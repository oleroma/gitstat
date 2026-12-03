package gitstat.phone

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.glance.appwidget.updateAll
import gitstat.core.Commit
import gitstat.core.CommitDetail
import gitstat.core.Local
import gitstat.core.LocalStatus
import gitstat.core.GitHub
import gitstat.core.GitHubException
import gitstat.core.News
import gitstat.core.NewsKind
import gitstat.core.news
import gitstat.core.Repo
import gitstat.core.Snapshot
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

/** What the screens show. */
data class UiState(
    val signedIn: Boolean = false,
    val snapshot: Snapshot? = null,
    val refreshing: Boolean = false,
    val problem: String? = null,
    val notify: Boolean = true,
    val rows: Boolean = false,
    /** The kinds of news told ([gitstat.core.NewsKind] names). */
    val newsOn: Set<String> = emptySet(),
    /** Repos hidden from every view, by slug. */
    val hidden: Set<String> = emptySet(),
    /** The repos on the phone, as last read. */
    val local: List<LocalStatus> = emptyList(),
    /** The folder whose repos are read. */
    val localRoot: String = "",
    /** The repo being cloned, by slug. */
    val cloning: String? = null,
)

/**
 * The one place that reads GitHub, for the app, the widget and the background refresh alike:
 * one read at a time, saved to the [Store], then the widget is redrawn and newly red repos
 * notified.
 */
object Hub {
    private val _state = MutableStateFlow(UiState())
    val state: StateFlow<UiState> = _state.asStateFlow()
    private val lock = Mutex()
    @Volatile private var loaded = false
    /** The last refresh failed for want of a connection; the background read retries soon. */
    @Volatile var offline = false
        private set

    fun load(context: Context) {
        if (loaded) return
        synchronized(this) {
            if (loaded) return
            val store = Store(context)
            saved = store.snapshot()
            _state.value = UiState(
                signedIn = store.token != null,
                snapshot = saved,
                local = store.local(),
                localRoot = store.localRoot,
                problem = store.problem,
                notify = store.notify,
                rows = store.rows,
                newsOn = store.newsOn,
                hidden = store.hidden,
            )
            loaded = true
        }
    }

    /** Reads GitHub now, then the repos on the phone. Returns the problem, or null when it worked. */
    suspend fun refresh(context: Context): String? = lock.withLock {
        load(context)
        val store = Store(context)
        val token = store.token ?: return@withLock "Not signed in"
        _state.update { it.copy(refreshing = true) }
        try {
            val before = saved ?: withContext(Dispatchers.IO) { store.snapshot() }
            offline = false
            val problem = try {
                val read = withContext(Dispatchers.IO) { GitHub(GitHub.https(token)).read() }
                // History read further by scrolling stays, so a refresh doesn't cut trees short again.
                val was = before?.repos?.associateBy { it.slug }.orEmpty()
                val snap = read.copy(repos = read.repos.map { GitHub.keepDepth(it, was[it.slug]) })
                publish(store, snap)
                if (store.notify) tell(context, news(before, snap, NewsKind.entries.filter { it.name in store.newsOn }.toSet()).filter { it.kind.name in store.newsOn })
                null
            } catch (e: GitHubException) {
                offline = e.offline
                if (e.offline) {
                    before?.let { "Offline. Showing what was read ${ago(it.readAt)}." } ?: "Offline. Pull down to read once connected."
                } else {
                    e.message ?: "GitHub couldn't be read"
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                "Couldn't read GitHub: ${e.message ?: e.javaClass.simpleName}"
            }
            if (!offline) readLocal(store, token, fetch = true)
            store.problem = problem
            _state.update { it.copy(problem = problem) }
            runCatching { GitstatWidget().updateAll(context) }
            problem
        } finally {
            // Also when the screen that asked is closed mid-read.
            _state.update { it.copy(refreshing = false) }
        }
    }

    /** Reads only the repo [slug] again, and its clone, as a pull down in its page asks. Returns the problem, or null. */
    suspend fun refreshRepo(context: Context, slug: String): String? = lock.withLock {
        load(context)
        val store = Store(context)
        val token = store.token ?: return@withLock "Not signed in"
        val before = saved ?: return@withLock null
        val repo = before.repos.firstOrNull { it.slug == slug } ?: return@withLock null
        _state.update { it.copy(refreshing = true) }
        try {
            val problem = try {
                val fresh = GitHub.keepDepth(withContext(Dispatchers.IO) { GitHub(GitHub.https(token)).readOne(repo) }, repo)
                val snap = before.copy(repos = before.repos.map { if (it.slug == slug) fresh else it })
                publish(store, snap)
                if (store.notify) tell(context, news(before, snap, NewsKind.entries.filter { it.name in store.newsOn }.toSet()).filter { it.kind.name in store.newsOn })
                null
            } catch (e: GitHubException) {
                if (e.offline) "Offline. ${repo.name} couldn't be read." else e.message ?: "${repo.name} couldn't be read"
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                "Couldn't read ${repo.name}: ${e.message ?: e.javaClass.simpleName}"
            }
            if (problem == null) readLocal(store, token, fetch = true, only = slug)
            _state.update { it.copy(problem = problem) }
            runCatching { GitstatWidget().updateAll(context) }
            problem
        } finally {
            _state.update { it.copy(refreshing = false) }
        }
    }

    private val reading = java.util.Collections.synchronizedSet(HashSet<String>())

    /**
     * Reads older history for the repo [slug], as scrolling to the end of its tree asks; quiet,
     * as a page loading more is. A second ask while one runs is dropped. A cloned repo's tree
     * already holds its whole history.
     */
    suspend fun more(context: Context, slug: String) {
        if (histories.containsKey(slug.lowercase()) || !reading.add(slug)) return
        try {
            lock.withLock {
                val store = Store(context)
                val token = store.token ?: return@withLock
                val before = saved ?: return@withLock
                val repo = before.repos.firstOrNull { it.slug == slug } ?: return@withLock
                if (GitHub.openEnds(repo.commits).isEmpty()) return@withLock
                val fresh = runCatching {
                    withContext(Dispatchers.IO) { GitHub(GitHub.https(token)).more(repo) }
                }.getOrNull() ?: return@withLock
                if (fresh.commits.size == repo.commits.size) return@withLock
                publish(store, before.copy(repos = before.repos.map { if (it.slug == slug) fresh else it }))
            }
        } finally {
            reading.remove(slug)
        }
    }

    /** The snapshot as GitHub read it, as saved: what the widget draws. The screens show it with the clones' trees. */
    @Volatile private var saved: Snapshot? = null
    /** Each cloned repo's whole history, by lowercased slug, read from its clone. */
    private val histories = java.util.concurrent.ConcurrentHashMap<String, List<Commit>>()

    private fun shown(s: Snapshot?): Snapshot? = s?.let { snap ->
        if (histories.isEmpty()) snap else snap.copy(
            repos = snap.repos.map { r -> histories[r.slug.lowercase()]?.let { r.copy(commits = it) } ?: r },
        )
    }

    private suspend fun publish(store: Store, snap: Snapshot) {
        saved = snap
        withContext(Dispatchers.IO) { store.save(snap) }
        _state.update { it.copy(snapshot = shown(snap)) }
    }

    /** The phone may read the watched folder: All files access, which shared storage asks for. */
    fun canReadFiles(): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.R || android.os.Environment.isExternalStorageManager()

    /**
     * Reads the repos under the watched folder (fetching first when [fetch]), and the trees of
     * those cloned from GitHub. With [only], just the clone of that repo.
     */
    private suspend fun readLocal(store: Store, token: String?, fetch: Boolean, only: String? = null) {
        if (!canReadFiles()) return
        val root = File(store.localRoot)
        val statuses = withContext(Dispatchers.IO) {
            val old = _state.value.local
            val dirs = if (only == null) Local.find(root) else {
                old.filter { it.slug.equals(only, ignoreCase = true) }.map { File(it.path) }
            }
            if (only != null && dirs.isEmpty()) return@withContext old
            val read = dirs.map { Local.check(root, it, token, fetch) }
            for (st in read) {
                val slug = st.slug?.lowercase() ?: continue
                if (st.error != null && !st.fetchFailed) continue
                runCatching { Local.history(File(st.path)) }.getOrNull()?.let { histories[slug] = it }
            }
            if (only == null) {
                val cloned = read.mapNotNull { it.slug?.lowercase() }.toSet()
                histories.keys.retainAll(cloned)
                read
            } else {
                old.map { o -> read.firstOrNull { it.path == o.path } ?: o }
            }
        }
        withContext(Dispatchers.IO) { store.saveLocal(statuses) }
        _state.update { it.copy(local = statuses, snapshot = shown(saved)) }
    }

    /** Reads the repos on the phone without fetching, as the app opens. */
    suspend fun loadLocal(context: Context) = lock.withLock {
        load(context)
        val store = Store(context)
        readLocal(store, store.token, fetch = false)
    }

    fun setLocalRoot(context: Context, path: String) {
        Store(context).localRoot = path
        _state.update { it.copy(localRoot = Store(context).localRoot) }
    }

    /** Clones [repo] with its whole history into the watched folder. Returns the problem, or null. */
    suspend fun clone(context: Context, repo: Repo): String? = lock.withLock {
        load(context)
        val store = Store(context)
        if (!canReadFiles()) return@withLock "Allow gitstat to read files first (⋮ > Local repos…)."
        val dir = File(store.localRoot, repo.name)
        if (dir.exists()) return@withLock "${dir.path} is already there."
        _state.update { it.copy(cloning = repo.slug) }
        try {
            val problem = withContext(Dispatchers.IO) {
                try {
                    File(store.localRoot).mkdirs()
                    Local.clone("${repo.url}.git", dir, store.token)
                    null
                } catch (e: Exception) {
                    "Couldn't clone ${repo.name}: ${e.message ?: e.javaClass.simpleName}"
                }
            }
            readLocal(store, store.token, fetch = false)
            problem
        } finally {
            _state.update { it.copy(cloning = null) }
        }
    }

    /** Saves [token] and reads with it; a token GitHub refuses isn't kept. */
    suspend fun signIn(context: Context, token: String): String? {
        load(context)
        val store = Store(context)
        store.token = token.trim()
        _state.update { it.copy(signedIn = true, problem = null) }
        val problem = refresh(context)
        if (problem != null && _state.value.snapshot == null) {
            store.forget()
            _state.update { it.copy(signedIn = false, problem = problem) }
        }
        return problem
    }

    suspend fun signOut(context: Context) {
        Store(context).forget()
        saved = null
        histories.clear()
        _state.value = Store(context).let { UiState(notify = it.notify, newsOn = it.newsOn, localRoot = it.localRoot) }
        runCatching { GitstatWidget().updateAll(context) }
    }

    fun setNotify(context: Context, on: Boolean) {
        Store(context).notify = on
        _state.update { it.copy(notify = on) }
    }

    fun setHidden(context: Context, slugs: Set<String>) {
        Store(context).hidden = slugs
        _state.update { it.copy(hidden = slugs) }
        kotlinx.coroutines.MainScope().launch { runCatching { GitstatWidget().updateAll(context) } }
    }

    fun setNews(context: Context, kinds: Set<String>) {
        Store(context).newsOn = kinds
        _state.update { it.copy(newsOn = kinds) }
    }

    fun setRows(context: Context, on: Boolean) {
        Store(context).rows = on
        _state.update { it.copy(rows = on) }
    }

    /** A commit's whole message and size, for its card. */
    suspend fun commit(context: Context, repo: Repo, id: String): Result<CommitDetail> {
        val token = Store(context).token ?: return Result.failure(GitHubException("Not signed in"))
        return withContext(Dispatchers.IO) {
            runCatching { GitHub(GitHub.https(token)).commit(repo, id) }
        }
    }

    const val CHANNEL = "red"

    fun createChannel(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val channel = NotificationChannel(
            CHANNEL,
            context.getString(R.string.channel_red),
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply { description = context.getString(R.string.channel_red_description) }
        nm.createNotificationChannel(channel)
    }

    /** Tells [items], one notification each, as the PC's notifications do. */
    private fun tell(context: Context, items: List<News>) {
        if (items.isEmpty()) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        val open = PendingIntent.getActivity(
            context,
            0,
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val nm = NotificationManagerCompat.from(context)
        for (item in items) {
            val n = NotificationCompat.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle(item.title)
                .setContentText(item.text)
                .setStyle(NotificationCompat.BigTextStyle().bigText(item.text))
                .setContentIntent(open)
                .setAutoCancel(true)
                .build()
            try {
                nm.notify(item.key.hashCode(), n)
            } catch (e: SecurityException) {
                return
            }
        }
    }
}

fun branchCount(n: Int) = if (n == 1) "1 branch" else "$n branches"
