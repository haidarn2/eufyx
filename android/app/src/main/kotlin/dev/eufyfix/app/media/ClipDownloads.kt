package dev.eufyfix.app.media

import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.compose.runtime.mutableStateMapOf
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.RecordedEvent
import dev.eufyfix.core.api.StreamHandle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.time.LocalDateTime

/**
 * Downloading event clips from the events list (one row, or a selection): each recording is read from the HomeBase
 * again (as the player does) and written straight into an MP4 in Movies/eufyX, one at a time. It lives with the app,
 * not a screen, so a download carries on when the list scrolls or the screen changes. Nothing is sent to the
 * HomeBase but the recording reads.
 */
object ClipDownloads {
    /** "sn/id" of each clip waiting or downloading (rows show a spinner). */
    val busy = mutableStateMapOf<String, Boolean>()
    fun isBusy(e: RecordedEvent) = busy.containsKey(key(e))
    /** "sn/id" of each clip saved since the events page was last opened (rows show a check; cleared on leaving). */
    val saved = androidx.compose.runtime.mutableStateListOf<String>()
    fun isSaved(e: RecordedEvent) = key(e) in saved
    private fun key(e: RecordedEvent) = e.sn + "/" + e.id

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val main = Handler(Looper.getMainLooper())
    private val queue = ArrayDeque<Pair<AppModel, RecordedEvent>>()
    private var running = false
    private var asked = 0
    private var savedCount = 0
    private var firstError: String? = null

    /** Queue these clips (oldest first); a clip already waiting is skipped. Main thread. */
    fun request(model: AppModel, events: List<RecordedEvent>, cameraName: (String) -> String) {
        if (!running && queue.isEmpty()) { asked = 0; savedCount = 0; firstError = null }
        for (e in events.sortedBy { it.start }) {
            if (isBusy(e)) continue
            busy[key(e)] = true
            queue.addLast(model to e)
            names[key(e)] = cameraName(e.sn)
            asked++
        }
        if (asked > 1 && !running) toast(model, "Downloading $asked clips to ${MediaSaver.MOVIES}…")
        if (!running) next()
    }

    private val names = HashMap<String, String>()

    private fun next() {
        val (model, e) = queue.removeFirstOrNull() ?: return finishRun()
        running = true
        scope.launch {
            val err = try { download(model, e) } catch (ex: Exception) { ex.message ?: ex.javaClass.simpleName }
            if (err == null) { savedCount++; saved += key(e) } else if (firstError == null) firstError = err
            busy.remove(key(e))
            names.remove(key(e))
            if (queue.isEmpty()) {
                running = false
                report(model)
            } else next()
        }
    }

    private fun finishRun() { running = false }

    /** One clip into Movies/eufyX; null when saved, else why not. */
    private suspend fun download(model: AppModel, e: RecordedEvent): String? {
        val app = model.getApplication<android.app.Application>()
        val at = runCatching { LocalDateTime.parse(e.start.replace(' ', 'T')) }.getOrDefault(LocalDateTime.now())
        val file = withContext(Dispatchers.IO) { MediaSaver.newVideo(app, MediaSaver.fileName("${names[key(e)] ?: "camera"} event", "mp4", at)) }
        val done = kotlinx.coroutines.CompletableDeferred<Mp4Recorder.Result>()
        val rec = Mp4Recorder(file.file.fileDescriptor) { res -> done.complete(res) }
        var handle: StreamHandle? = null
        try {
            handle = try { model.backend.eventPlayback(e.sn, e.id, rec) } catch (ex: Exception) { rec.finish(ex.message); null }
            // The download ends by itself (the station's finish frame); never wait forever.
            val watchdog = scope.launch { delay(120_000); rec.finish("the download took too long") }
            val res = done.await()
            watchdog.cancel()
            return withContext(Dispatchers.IO) {
                // A download that stopped early (went quiet, session lost, too slow) is a cut-off clip: not kept.
                if (res.ok && res.error == null) { MediaSaver.publish(app, file); null }
                else { quiet { MediaSaver.discard(app, file) }; res.error ?: "nothing came" }
            }
        } finally {
            quiet { handle?.close() }
        }
    }

    private fun report(model: AppModel) {
        val n = asked
        val msg = when {
            firstError == null && n == 1 -> "Clip saved to ${MediaSaver.MOVIES}"
            firstError == null -> "$n clips saved to ${MediaSaver.MOVIES}"
            savedCount == 0 -> "Couldn't download ${if (n == 1) "the clip" else "the clips"}: $firstError"
            else -> "$savedCount of $n clips saved to ${MediaSaver.MOVIES}; the rest failed: $firstError"
        }
        toast(model, msg)
    }

    private fun toast(model: AppModel, s: String) = main.post {
        Toast.makeText(model.getApplication(), s, if (s.length > 40) Toast.LENGTH_LONG else Toast.LENGTH_SHORT).show()
    }
}
