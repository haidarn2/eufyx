package dev.eufyfix.app.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.Dp
import dev.eufyfix.app.R

/** eufy's own product pictures (from its app), by model code. */
private val PICTURES = mapOf(
    "T8030" to R.drawable.device_t8030, // HomeBase 3
    "T8160" to R.drawable.device_t8160, // eufyCam 3
    "T8172" to R.drawable.device_t8172, // eufyCam S4
    "T8506" to R.drawable.device_t8506, // Smart Lock C220
    "T8600" to R.drawable.device_t8600, // eufyCam Professional Solo
)

/** The product picture for a model code: exact match, else its first five characters; null when there's none. */
internal fun devicePicture(model: String?): Int? {
    val m = model?.trim()?.uppercase()?.ifEmpty { null } ?: return null
    return PICTURES[m] ?: PICTURES[m.take(5)]
}

/** A product picture, fitted into a [size] square (transparent, no box behind it). */
@Composable
internal fun DevicePicture(res: Int, size: Dp, modifier: Modifier = Modifier) {
    Image(painterResource(res), null, contentScale = ContentScale.Fit, modifier = modifier.size(size))
}
