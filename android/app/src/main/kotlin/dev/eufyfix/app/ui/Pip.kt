package dev.eufyfix.app.ui

import android.app.Activity
import android.app.PictureInPictureParams
import android.content.pm.PackageManager
import android.os.Build
import android.util.Rational
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.eufyfix.app.media.quiet

/**
 * Picture-in-picture for the player (live and playback): the picture keeps playing in a small window over other apps.
 * The player says when it wants it ([PipRequest]); leaving the app then shrinks it into the window (Android 12+ does
 * that itself; before, [MainActivity] asks on the user's leave), or the player's menu does it at once. While in the
 * window ([active]) the player shows only the picture.
 */
object Pip {
    /** The activity is in picture-in-picture now. */
    var active by mutableStateOf(false)

    /** The picture's shape while the player wants picture-in-picture on leaving (null: it doesn't). */
    @Volatile var wanted: Rational? = null
        private set

    fun supported(activity: Activity?): Boolean =
        activity != null && activity.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)

    /** Android's allowed range for the window's shape is 1:2.39 to 2.39:1. */
    fun aspect(width: Int, height: Int): Rational? {
        if (width <= 0 || height <= 0) return null
        val r = width.toDouble() / height
        return when {
            r > 2.39 -> Rational(239, 100)
            r < 1 / 2.39 -> Rational(100, 239)
            else -> Rational(width, height)
        }
    }

    private fun params(aspect: Rational?, auto: Boolean): PictureInPictureParams {
        val b = PictureInPictureParams.Builder()
        if (aspect != null) b.setAspectRatio(aspect)
        if (Build.VERSION.SDK_INT >= 31) {
            b.setAutoEnterEnabled(auto)
            b.setSeamlessResizeEnabled(true)
        }
        return b.build()
    }

    internal fun want(activity: Activity, aspect: Rational?) {
        wanted = aspect
        quiet { activity.setPictureInPictureParams(params(aspect, auto = aspect != null)) }
    }

    /** Into the small window now (the player's menu). */
    fun enter(activity: Activity?): Boolean {
        if (!supported(activity)) return false
        return runCatching { activity!!.enterPictureInPictureMode(params(wanted, auto = wanted != null)) }.getOrDefault(false)
    }

    /** The user is leaving the app (home, recents): before Android 12 the activity asks for the window itself. */
    fun onUserLeaveHint(activity: Activity) {
        if (Build.VERSION.SDK_INT < 31 && wanted != null && !active) enter(activity)
    }
}

/** While on screen with a picture of this shape, the player wants picture-in-picture when the app is left. */
@Composable
fun PipRequest(activity: Activity?, aspect: Rational?) {
    DisposableEffect(activity, aspect) {
        if (activity != null && Pip.supported(activity)) Pip.want(activity, aspect)
        onDispose { if (activity != null && Pip.supported(activity)) Pip.want(activity, null) }
    }
}
