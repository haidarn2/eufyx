package dev.eufyfix.app.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

private val TRACK_W = 46.dp
private val TRACK_H = 26.dp
private val KNOB = 20.dp
private val KNOB_INSET = 3.dp
private val trackOff = Color(0x8C0F1116)
private val trackOn = Color(0xF2FFFFFF) // flat white, like the Live pill
private val edge = Color(0x40FFFFFF)

/**
 * A camera card's on/off switch, over the picture's top-right corner: a small see-through capsule whose knob (with a
 * power glyph) slides right and turns the track green when the camera is on.
 *
 * Turning on is one tap. Turning off asks first: the tap opens a red "Turn off" pill beside the switch, which does
 * it; tapping the switch again (or waiting 4 s) cancels, so a stray double tap never switches a camera off. While the
 * station works on it the knob sits at the new side with a spinner; success ticks, failure buzzes, snaps back and
 * says so for a few seconds.
 *
 * `pending`: the state being asked for while a command runs (null when idle). `onSwitch(on, done)` sends it and calls
 * `done(null)` once the station confirmed it, or `done(error)`.
 */
@Composable
internal fun PowerSwitch(
    on: Boolean,
    name: String,
    pending: Boolean?,
    onSwitch: (Boolean, (Throwable?) -> Unit) -> Unit,
    modifier: Modifier = Modifier,
) {
    val haptics = LocalHapticFeedback.current
    var confirming by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    val busy = pending != null
    val shown = pending ?: on

    LaunchedEffect(confirming) { if (confirming) { delay(4_000); confirming = false } }
    LaunchedEffect(failed) { if (failed) { delay(3_000); failed = false } }
    // The camera changed under us (a refresh, the eufy app): a question about the old state no longer applies.
    LaunchedEffect(on) { confirming = false }

    fun send(target: Boolean) {
        confirming = false
        failed = false
        onSwitch(target) { err ->
            if (err == null) haptics.performHapticFeedback(HapticFeedbackType.Confirm)
            else { haptics.performHapticFeedback(HapticFeedbackType.Reject); failed = true }
        }
    }

    // What the pill says, kept as it was while it fades out (else "Turn off" turned into "Couldn't switch" for the
    // length of the fade after a tap on it).
    val pillVisible = (confirming || failed) && !busy
    var asking by remember { mutableStateOf(true) }
    if (pillVisible) asking = confirming

    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        AnimatedVisibility(
            visible = pillVisible,
            enter = fadeIn() + expandHorizontally(expandFrom = Alignment.End),
            exit = fadeOut() + shrinkHorizontally(shrinkTowards = Alignment.End),
        ) {
            val shape = RoundedCornerShape(50)
            Box(
                Modifier.height(44.dp).then(if (asking) Modifier.clickable(role = Role.Button) { send(false) } else Modifier),
                contentAlignment = Alignment.Center,
            ) {
                Row(
                    Modifier.height(TRACK_H).clip(shape)
                        .background(if (asking) Color(0xE6E5534B) else Color(0xBF14161C))
                        .border(1.dp, if (asking) Color(0x59FFFFFF) else edge, shape)
                        .padding(horizontal = 11.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (asking) {
                        Icon(Ic.power, null, tint = Color.White, modifier = Modifier.size(13.dp))
                        Spacer(Modifier.width(5.dp))
                    }
                    Text(
                        if (asking) "Turn off" else "Couldn't switch",
                        color = if (asking) Color.White else Color(0xFFFF8A83),
                        fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, softWrap = false,
                    )
                }
            }
        }
        val knobX by animateDpAsState(if (shown) TRACK_W - KNOB - KNOB_INSET * 2 else 0.dp, label = "knob")
        val track by animateColorAsState(if (shown) trackOn else trackOff, label = "track")
        val glyph by animateColorAsState(if (shown) Color.White else Color(0xFF59606E), label = "glyph")
        // 44 dp of touch around the 46×26 capsule.
        Box(
            Modifier.size(width = TRACK_W + 10.dp, height = 44.dp)
                .clickable(enabled = !busy, role = Role.Switch) {
                    when {
                        confirming -> confirming = false
                        on -> { confirming = true; haptics.performHapticFeedback(HapticFeedbackType.ContextClick) }
                        else -> send(true)
                    }
                }
                .semantics {
                    contentDescription = "$name power"
                    stateDescription = when {
                        busy -> if (shown) "Switching on" else "Switching off"
                        on -> "On"
                        else -> "Off"
                    }
                },
            contentAlignment = Alignment.Center,
        ) {
            val shape = RoundedCornerShape(50)
            Box(
                Modifier.size(TRACK_W, TRACK_H).clip(shape).background(track).border(1.dp, edge, shape).padding(KNOB_INSET),
                contentAlignment = Alignment.CenterStart,
            ) {
                Box(
                    Modifier.offset(x = knobX).size(KNOB).clip(CircleShape).background(if (shown) Color(0xFF15181E) else Color(0xFFC7CCD6)),
                    contentAlignment = Alignment.Center,
                ) {
                    if (busy) CircularProgressIndicator(Modifier.size(12.dp), color = glyph, strokeWidth = 1.8.dp)
                    else Icon(Ic.power, null, tint = glyph, modifier = Modifier.size(13.dp))
                }
            }
        }
    }
}
