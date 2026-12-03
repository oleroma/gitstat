package gitstat.phone

import android.app.Application
import android.content.Context
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import java.util.concurrent.TimeUnit

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        // JGit, for the repos cloned on the phone: its config lives in the app's own folder.
        gitstat.core.Local.setUp(java.io.File(filesDir, "git"))
        Hub.createChannel(this)
        RefreshWorker.schedule(this)
    }
}

/** The background refresh: every 15 minutes (the shortest Android allows), when online. */
class RefreshWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        if (Store(applicationContext).token == null) return Result.success()
        Hub.refresh(applicationContext)
        // Offline: try again once connected (WorkManager backs off); any other failure waits for the next run.
        return if (Hub.offline && runAttemptCount < 5) Result.retry() else Result.success()
    }

    companion object {
        private const val NAME = "refresh"

        fun schedule(context: Context) {
            val request = PeriodicWorkRequestBuilder<RefreshWorker>(15, TimeUnit.MINUTES)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .build()
            WorkManager.getInstance(context)
                .enqueueUniquePeriodicWork(NAME, ExistingPeriodicWorkPolicy.KEEP, request)
        }
    }
}
