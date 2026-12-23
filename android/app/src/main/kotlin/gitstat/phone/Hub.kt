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
import gitstat.core.Tree
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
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
    /** The kinds of news told. */
    val newsOn: Set<NewsKind> = emptySet(),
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
    /** Counts the sign-outs: a read begun before one may neither save nor show what it brings. */
    @Volatile private var session = 0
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
        val now = session
        val token = store.token ?: return@withLock "Not signed in"
        _state.update { it.copy(refreshing = true) }
        try {
            val before = saved ?: withContext(Dispatchers.IO) { store.snapshot() }
            offline = false
            val problem = try {
                val read = withContext(Dispatchers.IO) { reader(token, now).read(before = before) }
                // History read further by scrolling stays, so a refresh doesn't cut trees short again.
                val was = before?.repos?.associateBy { it.slug }.orEmpty()
                val snap = read.copy(repos = read.repos.map { GitHub.keepDepth(it, was[it.slug]) })
                if (!publish(store, snap, now)) return@withLock null
                tellNews(context, store, before, snap)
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
            if (now != session) return@withLock null
            if (!offline) readLocal(context, store, token, fetch = true)
            if (now != session) return@withLock null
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
        val now = session
        val token = store.token ?: return@withLock "Not signed in"
        val before = saved ?: return@withLock null
        val repo = before.repos.firstOrNull { it.slug == slug } ?: return@withLock null
        _state.update { it.copy(refreshing = true) }
        try {
            val problem = try {
                val fresh = GitHub.keepDepth(withContext(Dispatchers.IO) { reader(token, now).readOne(repo) }, repo)
                val snap = before.copy(repos = before.repos.map { if (it.slug == slug) fresh else it })
                if (!publish(store, snap, now)) return@withLock null
                tellNews(context, store, before, snap)
                null
            } catch (e: GitHubException) {
                if (e.offline) "Offline. ${repo.name} couldn't be read." else e.message ?: "${repo.name} couldn't be read"
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                "Couldn't read ${repo.name}: ${e.message ?: e.javaClass.simpleName}"
            }
            if (now != session) return@withLock null
            if (problem == null) readLocal(context, store, token, fetch = true, only = slug)
            if (now != session) return@withLock null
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
     * already holds its whole history, unless its clone is far behind GitHub.
     */
    suspend fun more(context: Context, slug: String) {
        // A clone this long is cut short on purpose.
        if ((histories[slug.lowercase()]?.size ?: 0) >= Local.MAX_HISTORY) return
        if (!reading.add(slug)) return
        try {
            lock.withLock {
                val store = Store(context)
                val now = session
                val token = store.token ?: return@withLock
                val before = saved ?: return@withLock
                val repo = before.repos.firstOrNull { it.slug == slug } ?: return@withLock
                val tree = withHistory(repo)
                if (GitHub.openEnds(tree.commits).isEmpty()) return@withLock
                val read = runCatching {
                    withContext(Dispatchers.IO) { reader(token, now).more(tree) }
                }.getOrNull() ?: return@withLock
                if (read.commits.size == tree.commits.size) return@withLock
                // What was read is kept with GitHub's own commits: the clone keeps its own.
                val had = tree.commits.mapTo(HashSet()) { it.id }
                val older = read.commits.filter { it.id !in had }
                val fresh = repo.copy(commits = Tree.order(repo.commits + older))
                publish(store, before.copy(repos = before.repos.map { if (it.slug == slug) fresh else it }), now)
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
            repos = snap.repos.map(::withHistory),
        )
    }

    /** [repo] with its clone's whole history, when it has one. */
    private fun withHistory(repo: Repo): Repo =
        histories[repo.slug.lowercase()]?.let { GitHub.withClone(repo, it) } ?: repo

    /** Reads GitHub with [token] for as long as [begun]'s session lasts: signed out, it asks nothing more. */
    private fun reader(token: String, begun: Int): GitHub {
        val post = GitHub.https(token)
        return GitHub { query ->
            if (begun != session) throw GitHubException("Signed out", fatal = true)
            post(query)
        }
    }

    /** Saves and shows [snap], read in the session [begun]; false when that has been signed out of. */
    private suspend fun publish(store: Store, snap: Snapshot, begun: Int): Boolean = withContext(Dispatchers.IO) {
        val shown = shown(snap)
        synchronized(this@Hub) {
            if (begun != session) return@withContext false
            saved = snap
            store.save(snap)
            _state.update { it.copy(snapshot = shown) }
        }
        true
    }

    /** Tells what is new in [now] since [before], of the kinds asked for; hidden repos have no news. */
    private fun tellNews(context: Context, store: Store, before: Snapshot?, now: Snapshot) {
        if (!store.notify) return
        val on = store.newsOn
        val hidden = store.hidden
        tell(context, news(before, now, on).filter { it.kind in on && it.slug !in hidden })
    }

    /**
     * The phone may read and write the watched folder in shared storage: with All files access
     * from Android 11 on, with [STORAGE] before it.
     */
    fun canReadFiles(context: Context): Boolean =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            android.os.Environment.isExternalStorageManager()
        } else {
            STORAGE.all { ContextCompat.checkSelfPermission(context, it) == PackageManager.PERMISSION_GRANTED }
        }

    /** The permissions shared storage asks for before Android 11. */
    val STORAGE = arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE, Manifest.permission.WRITE_EXTERNAL_STORAGE)

    /**
     * Reads the repos under the watched folder (fetching first when [fetch]), and the trees of
     * those cloned from GitHub. With [only], just the clone of that repo.
     */
    private suspend fun readLocal(context: Context, store: Store, token: String?, fetch: Boolean, only: String? = null) {
        if (!canReadFiles(context)) return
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
        readLocal(context, store, store.token, fetch = false)
    }

    fun setLocalRoot(context: Context, path: String) {
        Store(context).localRoot = path
        _state.update { it.copy(localRoot = Store(context).localRoot) }
    }

    /** Clones [repo] with its whole history into the watched folder. Returns the problem, or null. */
    suspend fun clone(context: Context, repo: Repo): String? = lock.withLock {
        load(context)
        val store = Store(context)
        if (!canReadFiles(context)) return@withLock "Allow gitstat to read files first (⋮ > Local repos…)."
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
            readLocal(context, store, store.token, fetch = false)
            problem
        } finally {
            _state.update { it.copy(cloning = null) }
        }
    }

    /**
     * Reads GitHub with [token], and signs in with it once that worked: a token GitHub refuses, or
     * that couldn't be tried, isn't kept, and the sign-in screen stays. Returns the problem, or null.
     */
    suspend fun signIn(context: Context, token: String): String? = lock.withLock {
        load(context)
        val store = Store(context)
        val now = session
        val key = token.trim()
        val snap = try {
            withContext(Dispatchers.IO) { reader(key, now).read() }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            return@withLock e.message ?: "GitHub couldn't be read"
        }
        // The sign-in screen goes as soon as this is signed in, and what it started with it: the rest is done all the same.
        withContext(NonCancellable) {
            store.token = key
            store.problem = null
            publish(store, snap, now)
            _state.update { it.copy(signedIn = true, problem = null) }
            runCatching { GitstatWidget().updateAll(context) }
        }
        null
    }

    /**
     * Forgets the token and all that was read with it, at once: a read still running saves and
     * shows nothing more. The settings stay.
     */
    suspend fun signOut(context: Context) = withContext(NonCancellable) {
        val store = Store(context)
        withContext(Dispatchers.IO) {
            synchronized(this@Hub) {
                session++
                store.forget()
                saved = null
                histories.clear()
                _state.value = UiState(
                    notify = store.notify,
                    rows = store.rows,
                    newsOn = store.newsOn,
                    hidden = store.hidden,
                    localRoot = store.localRoot,
                )
            }
        }
        runCatching { GitstatWidget().updateAll(context) }
        Unit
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

    fun setNews(context: Context, kinds: Set<NewsKind>) {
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
