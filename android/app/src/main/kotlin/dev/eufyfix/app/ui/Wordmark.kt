package dev.eufyfix.app.ui

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle

/** The app's name as shown next to its mark: "eufyX" (eufy-fix), with the capital "X" in the accent colour. */
val Wordmark: AnnotatedString = buildAnnotatedString {
    append("eufy")
    withStyle(SpanStyle(color = C.accent)) { append("X") }
}
