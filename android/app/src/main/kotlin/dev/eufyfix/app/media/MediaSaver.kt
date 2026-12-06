package dev.eufyfix.app.media

import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.MediaStore
import java.time.LocalDateTime
import java.time.format.DateTimeFormatter

/**
 * Pictures and videos saved to the phone's shared storage, in an "eufyX" folder (Pictures/eufyX, Movies/eufyX) where
 * the gallery finds them. MediaStore, so no storage permission (Android 10+). A video is written while hidden
 * (pending) and shown once complete, or removed if it came to nothing.
 */
/** Run `block`, ignoring a failure (clean-up that may find nothing to clean). */
internal inline fun quiet(block: () -> Unit) {
    try { block() } catch (_: Exception) {}
}

object MediaSaver {
    const val FOLDER = "eufyX"
    val PICTURES = "Pictures/$FOLDER"
    val MOVIES = "Movies/$FOLDER"

    /** "<camera> 2026-12-06 14.03.22.<ext>", safe for any file system. */
    fun fileName(camera: String, ext: String, at: LocalDateTime = LocalDateTime.now()): String {
        val clean = camera.replace(Regex("[\\\\/:*?\"<>|\\p{Cntrl}]"), " ").trim().ifEmpty { "camera" }.take(60)
        return "$clean ${at.format(DateTimeFormatter.ofPattern("yyyy-MM-dd HH.mm.ss"))}.$ext"
    }

    /** Save a JPEG into Pictures/eufyX; returns its content URI. */
    fun saveJpeg(context: Context, name: String, picture: Bitmap, quality: Int = 92): Uri {
        val r = context.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.Images.Media.DISPLAY_NAME, name)
            put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg")
            put(MediaStore.Images.Media.RELATIVE_PATH, PICTURES)
            put(MediaStore.Images.Media.IS_PENDING, 1)
        }
        val uri = r.insert(MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY), values)
            ?: throw IllegalStateException("the gallery wouldn't take the picture")
        try {
            r.openOutputStream(uri)?.use { if (!picture.compress(Bitmap.CompressFormat.JPEG, quality, it)) throw IllegalStateException("couldn't encode the picture") }
                ?: throw IllegalStateException("couldn't open the picture file")
            r.update(uri, ContentValues().apply { put(MediaStore.Images.Media.IS_PENDING, 0) }, null, null)
            return uri
        } catch (e: Exception) {
            quiet { r.delete(uri, null, null) }
            throw e
        }
    }

    /** A new, hidden MP4 in Movies/eufyX, open for writing. [publish] or [discard] it when done. */
    class PendingVideo(val uri: Uri, val file: ParcelFileDescriptor, val name: String)

    fun newVideo(context: Context, name: String): PendingVideo {
        val r = context.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.Video.Media.DISPLAY_NAME, name)
            put(MediaStore.Video.Media.MIME_TYPE, "video/mp4")
            put(MediaStore.Video.Media.RELATIVE_PATH, MOVIES)
            put(MediaStore.Video.Media.IS_PENDING, 1)
        }
        val uri = r.insert(MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY), values)
            ?: throw IllegalStateException("the gallery wouldn't take the video")
        val fd = try {
            r.openFileDescriptor(uri, "rw") ?: throw IllegalStateException("couldn't open the video file")
        } catch (e: Exception) {
            quiet { r.delete(uri, null, null) }
            throw e
        }
        return PendingVideo(uri, fd, name)
    }

    fun publish(context: Context, v: PendingVideo) {
        quiet { v.file.close() }
        context.contentResolver.update(v.uri, ContentValues().apply { put(MediaStore.Video.Media.IS_PENDING, 0) }, null, null)
    }

    fun discard(context: Context, v: PendingVideo) {
        quiet { v.file.close() }
        quiet { context.contentResolver.delete(v.uri, null, null) }
    }

    /** The share sheet for a saved file. */
    fun share(context: Context, uri: Uri, mime: String, title: String) {
        val send = Intent(Intent.ACTION_SEND).apply {
            type = mime
            putExtra(Intent.EXTRA_STREAM, uri)
            putExtra(Intent.EXTRA_TITLE, title)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        context.startActivity(Intent.createChooser(send, title).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}
