package dev.eufyfix.core.direct

import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.PtzOp
import dev.eufyfix.core.api.Range
import dev.eufyfix.core.api.StreamHandle
import kotlinx.coroutines.CoroutineScope

internal object ContinuousPlayback {
    fun open(b: DirectBackend, scope: CoroutineScope, sn: String, beginSec: Long, sink: MediaSink, speed: Int, audio: Boolean, log: (String) -> Unit): StreamHandle = TODO()
    suspend fun ranges(b: DirectBackend, sn: String, fromSec: Long, toSec: Long): List<Range> = TODO()
}

internal object EventPlayback {
    fun open(b: DirectBackend, scope: CoroutineScope, sn: String, eventId: String, sink: MediaSink, log: (String) -> Unit): StreamHandle = TODO()
}

internal object Control {
    suspend fun ptz(b: DirectBackend, sn: String, op: PtzOp): Unit = TODO()
    suspend fun setProperty(b: DirectBackend, sn: String, name: String, value: Any): Unit = TODO()
}
