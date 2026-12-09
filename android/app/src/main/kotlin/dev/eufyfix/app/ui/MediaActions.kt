package dev.eufyfix.app.ui

import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.app.media.MediaSaver
import dev.eufyfix.app.media.Mp4Recorder
import dev.eufyfix.app.media.StreamPlayer
import dev.eufyfix.app.media.quiet
import dev.eufyfix.core.api.RecordedEvent
import dev.eufyfix.core.api.StreamHandle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * The player's "keep this" actions, all local to the phone (nothing is sent to the camera beyond the reads a clip
 * download already does):
 *  - a snapshot: the picture on screen (the lens shown, at full size) as a JPEG in Pictures/eufyX;
 *  - record live: the stream's own frames into an MP4 in Movies/eufyX (no re-encoding), until stopped, the player
 *    leaves live or closes, or the stream changes codec;
 *  - save an event clip: downloads the event's recording from the HomeBase (as the player does) into an MP4 in
 *    Movies/eufyX, then offers the share sheet.
 */
class MediaActions(private val ctl: PlayerController, context: Context) {
    private val app = context.applicationContext
    /**
     * Its own scope, not the screen's: a recording or clip still has to be finished and saved after the player has
     * closed (that's what closing it does).
     */
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val main = Handler(Looper.getMainLooper())

    var recording by mutableStateOf(false)
        private set
    var recordStartedAt by mutableLongStateOf(0L)
        private set
    /** The event whose clip is being saved (null: none). */
    var savingClip by mutableStateOf<String?>(null)
        private set
    var shooting by mutableStateOf(false)
        private set

    private var recorder: Mp4Recorder? = null
    private var clipHandle: StreamHandle? = null
    private var clipRecorder: Mp4Recorder? = null

    private val cameraName: String get() = ctl.device?.name ?: ctl.sn

    private fun fail(what: String, e: Throwable?) {
        ctl.message = "$what: ${e?.message ?: "failed"}"
        scope.launch { delay(5_000); if (ctl.message?.startsWith(what) == true) ctl.message = null }
    }

    // ---- snapshot ----------------------------------------------------------------------------------------------

    fun canSnapshot(st: StreamPlayer.State) = st.width > 0 && st.height > 0 && ctl.player.renderer != null &&
        (st.phase == StreamPlayer.Phase.PLAYING || st.phase == StreamPlayer.Phase.ENDED)

    fun snapshot(st: StreamPlayer.State) {
        val r = ctl.player.renderer
        if (shooting || r == null || st.width <= 0 || st.height <= 0) return fail("Snapshot", IllegalStateException("no picture yet"))
        shooting = true
        // A dual-lens camera's frame holds both lenses stacked: keep the one shown (wide on top, PTZ below).
        val dual = LensView.stacked(st.width, st.height) // (a one-lens / PiP live picture is kept whole)
        val (t0, t1, h) = when {
            dual && ctl.lens == "wide" -> Triple(0.5f, 1f, st.height / 2)
            dual && ctl.lens == "ptz" -> Triple(0f, 0.5f, st.height / 2)
            else -> Triple(0f, 1f, st.height)
        }
        val name = MediaSaver.fileName(cameraName, "jpg")
        r.capture(t0, t1, st.width, h) { bmp ->
            scope.launch {
                try {
                    if (bmp == null) throw IllegalStateException("couldn't read the picture")
                    withContext(Dispatchers.IO) { MediaSaver.saveJpeg(app, name, bmp) }
                    ctl.showHint("Picture saved to ${MediaSaver.PICTURES}")
                } catch (e: Exception) {
                    fail("Snapshot", e)
                } finally {
                    bmp?.recycle()
                    shooting = false
                }
            }
        }
    }

    // ---- record live -------------------------------------------------------------------------------------------

    fun canRecord(st: StreamPlayer.State) = ctl.tab == "live" && st.phase == StreamPlayer.Phase.PLAYING

    fun toggleRecord(st: StreamPlayer.State) = if (recording) stopRecording() else startRecording(st)

    private fun startRecording(st: StreamPlayer.State) {
        if (recording || !canRecord(st)) return
        recording = true
        recordStartedAt = System.currentTimeMillis()
        scope.launch {
            val file = try {
                withContext(Dispatchers.IO) { MediaSaver.newVideo(app, MediaSaver.fileName(cameraName, "mp4")) }
            } catch (e: Exception) {
                recording = false
                return@launch fail("Recording", e)
            }
            if (!recording) return@launch MediaSaver.discard(app, file) // stopped meanwhile
            lateinit var rec: Mp4Recorder
            rec = Mp4Recorder(file.file.fileDescriptor) { res -> main.post { recordingDone(rec, file, res) } }
            recorder = rec
            ctl.player.tap = rec
        }
    }

    /** Stop recording live (the file is finished and saved); `why`: shown when it stopped on its own. */
    fun stopRecording(why: String? = null) {
        if (!recording) return
        recording = false
        val rec = recorder ?: return
        recorder = null
        if (ctl.player.tap === rec) ctl.player.tap = null
        rec.finish(why)
    }

    private fun recordingDone(rec: Mp4Recorder, file: MediaSaver.PendingVideo, res: Mp4Recorder.Result) {
        if (recorder === rec) {
            recorder = null
            recording = false
            if (ctl.player.tap === rec) ctl.player.tap = null
        }
        scope.launch {
            if (res.ok) {
                withContext(Dispatchers.IO) { quiet { MediaSaver.publish(app, file) } }
                ctl.showHint("Recording saved to ${MediaSaver.MOVIES} (${clock(res.durationMs)})" + (res.error?.let { " · stopped: $it" } ?: ""))
            } else {
                withContext(Dispatchers.IO) { MediaSaver.discard(app, file) }
                fail("Recording", IllegalStateException(res.error ?: "nothing was recorded"))
            }
        }
    }

    // ---- save an event clip -------------------------------------------------------------------------------------

    /** The event being watched: the clip playing, else the event under the playhead on the 24/7 timeline. */
    fun currentEvent(st: StreamPlayer.State): RecordedEvent? {
        if (ctl.tab != "playback") return null
        if (ctl.mode == "clip") return ctl.clip
        val sec = ctl.playheadSec(st.positionMs) ?: return null
        return ctl.events.firstOrNull { sec >= it.startSec - 2 && sec <= it.endSec }
    }

    fun saveClip(e: RecordedEvent) {
        if (savingClip != null) return
        savingClip = e.id
        val title = "${cameraName} ${e.start}"
        scope.launch {
            val file = try {
                withContext(Dispatchers.IO) { MediaSaver.newVideo(app, MediaSaver.fileName(cameraName, "mp4", eventTime(e))) }
            } catch (ex: Exception) {
                savingClip = null
                return@launch fail("Saving the clip", ex)
            }
            lateinit var rec: Mp4Recorder
            rec = Mp4Recorder(file.file.fileDescriptor) { res -> main.post { clipDone(rec, file, res, title) } }
            clipRecorder = rec
            clipHandle = try { ctl.model.backend.eventPlayback(ctl.sn, e.id, rec) } catch (ex: Exception) { rec.finish(ex.message); null }
            // The download ends by itself (the station's finish frame); never wait forever.
            delay(120_000)
            if (clipRecorder === rec) rec.finish("the download took too long")
        }
    }

    private fun clipDone(rec: Mp4Recorder, file: MediaSaver.PendingVideo, res: Mp4Recorder.Result, title: String) {
        if (clipRecorder !== rec) {
            // Abandoned (the player closed): the half-written file goes, or it stays behind as a pending video.
            kotlin.concurrent.thread(name = "clip-discard") { quiet { MediaSaver.discard(app, file) } }
            return
        }
        clipRecorder = null
        quiet { clipHandle?.close() }
        clipHandle = null
        savingClip = null
        scope.launch {
            // A download that stopped early (went quiet, session lost, too slow) is a cut-off clip: not shared as the event.
            if (res.ok && res.error == null) {
                withContext(Dispatchers.IO) { quiet { MediaSaver.publish(app, file) } }
                ctl.showHint("Clip saved to ${MediaSaver.MOVIES}")
                quiet { MediaSaver.share(app, file.uri, "video/mp4", title) }
            } else {
                withContext(Dispatchers.IO) { MediaSaver.discard(app, file) }
                fail("Saving the clip", IllegalStateException(res.error ?: "nothing came"))
            }
        }
    }

    /** The player is going: finish a recording (saved) and abandon a clip download. */
    fun close() {
        stopRecording()
        val rec = clipRecorder
        clipRecorder = null
        quiet { clipHandle?.close() }
        clipHandle = null
        savingClip = null
        rec?.finish("the player closed")
    }

    private fun eventTime(e: RecordedEvent): java.time.LocalDateTime =
        runCatching { java.time.LocalDateTime.parse(e.start.replace(' ', 'T')) }.getOrDefault(java.time.LocalDateTime.now())

    companion object {
        fun clock(ms: Long): String {
            val s = ms / 1000
            return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60) else "%d:%02d".format(s / 60, s % 60)
        }
    }
}

/** The recording's red "REC m:ss" pill (tap to stop). */
@Composable
fun RecordingPill(media: MediaActions, modifier: Modifier = Modifier) {
    if (!media.recording) return
    var now by androidx.compose.runtime.remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(media.recordStartedAt) { while (true) { now = System.currentTimeMillis(); delay(500) } }
    Row(
        modifier.clip(RoundedCornerShape(16.dp)).background(Color(0xCC000000)).border(1.dp, Color(0x66FF3B30), RoundedCornerShape(16.dp))
            .clickable(onClickLabel = "Stop recording") { media.stopRecording() }.padding(horizontal = 10.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(9.dp).clip(CircleShape).background(Color(0xFFFF3B30)))
        Spacer(Modifier.width(7.dp))
        Text("REC ${MediaActions.clock(now - media.recordStartedAt)}", color = Color.White, fontSize = 12.sp, fontWeight = FontWeight.Bold)
        Spacer(Modifier.width(8.dp))
        Icon(IcX.stop, "Stop recording", tint = Color.White, modifier = Modifier.size(12.dp))
    }
}

/** The "keep this" rows of the player's menu: snapshot, record / stop, save the clip, picture-in-picture. */
@Composable
fun MediaMenuItems(media: MediaActions, ctl: PlayerController, st: StreamPlayer.State, pip: (() -> Unit)?, close: () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        if (media.canSnapshot(st)) MenuAction(Ic.camera, if (media.shooting) "Saving the picture…" else "Save a picture") { media.snapshot(st); close() }
        if (media.recording) MenuAction(IcX.stop, "Stop recording") { media.stopRecording(); close() }
        else if (media.canRecord(st)) MenuAction(IcX.record, "Record to the phone", tint = Color(0xFFFF453A)) { media.toggleRecord(st); close() }
        val ev = media.currentEvent(st)
        if (ev != null) {
            val busy = media.savingClip != null
            MenuAction(IcX.share, if (busy) "Saving the clip…" else "Save & share this clip", busy = busy) { if (!busy) { media.saveClip(ev); close() } }
        }
        if (pip != null) MenuAction(IcX.pip, "Picture in picture") { close(); pip() }
    }
}

@Composable
private fun MenuAction(icon: ImageVector, label: String, tint: Color = C.text, busy: Boolean = false, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).clickable(onClick = onClick).padding(vertical = 7.dp), verticalAlignment = Alignment.CenterVertically) {
        if (busy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = C.text)
        else Icon(icon, null, tint = tint, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(10.dp))
        Text(label, color = C.text, fontSize = 14.sp)
    }
}
