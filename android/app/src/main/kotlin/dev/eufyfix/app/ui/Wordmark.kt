package dev.eufyfix.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp

/** The app's name as shown next to its mark: "eufyX" (eufy-fix), with the capital "X" in the accent colour. */
val Wordmark: AnnotatedString = buildAnnotatedString {
    append("eufy")
    withStyle(SpanStyle(color = C.accent)) { append("X") }
}

/**
 * The app's mark: a rounded square in the accent blue with two crossed strokes, the front one white and the back one
 * pale blue. Same proportions as the launcher icon and the web and Windows marks (strokes from 34% to 66% of the tile).
 */
@Composable
fun BrandMark(size: Dp, modifier: Modifier = Modifier) {
    Canvas(modifier.size(size)) {
        val s = this.size.minDimension
        drawRoundRect(C.accent, cornerRadius = CornerRadius(s * 0.232f))
        val a = s * 0.3393f
        val b = s * 0.6607f
        val w = s * 0.09375f
        drawLine(Color(0xFFC7DBFF), Offset(b, a), Offset(a, b), w, StrokeCap.Round)
        drawLine(Color.White, Offset(a, a), Offset(b, b), w, StrokeCap.Round)
    }
}
