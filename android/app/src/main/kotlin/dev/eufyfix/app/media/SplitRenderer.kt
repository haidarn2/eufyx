package dev.eufyfix.app.media

import android.graphics.SurfaceTexture
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLContext
import android.opengl.EGLDisplay
import android.opengl.EGLExt
import android.opengl.EGLSurface
import android.opengl.GLES11Ext
import android.opengl.GLES20
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Surface
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer

/**
 * Shows a dual-lens camera's stacked frame (wide lens on top, PTZ lens below) as two pictures side by side,
 * or (with [setCrop]) just a zoomed part of any frame.
 *
 * The decoder draws into [input] (a SurfaceTexture); each frame is drawn once onto the output surface with two
 * viewports: the top half on the left, the bottom half on the right. One GPU pass, no copies on the CPU. Each
 * frame arrives at its display time (the decoder releases it then) and is drawn straight away, so the jitter
 * buffer's timing holds and redraws (pan, zoom) are never queued behind a frame waiting for its time. Only used while the split layout is on screen.
 */
class SplitRenderer(output: Surface) {
    private val thread = HandlerThread("split-gl", android.os.Process.THREAD_PRIORITY_DISPLAY).apply { start() }
    private val handler = Handler(thread.looper)
    private var display: EGLDisplay = EGL14.EGL_NO_DISPLAY
    private var context: EGLContext = EGL14.EGL_NO_CONTEXT
    private var surface: EGLSurface = EGL14.EGL_NO_SURFACE
    private var program = 0
    private var tex = 0
    private var texture: SurfaceTexture? = null
    @Volatile private var width = 1
    @Volatile private var height = 1
    private val matrix = FloatArray(16)
    private var released = false
    private var config: EGLConfig? = null

    /**
     * More outputs showing the same frames (another view: the live grid shows a dual-lens camera's two lenses as two
     * tiles from one decoder, and a tile picked up is a copy following the finger), each with its own part of the frame
     * and place, like [setCrop] and [setTarget].
     */
    private class Extra(val surface: EGLSurface) {
        @Volatile var crop: FloatArray? = null
        @Volatile var target: FloatArray? = null
    }
    private val extras = java.util.concurrent.ConcurrentHashMap<String, Extra>()

    /** Run on the GL thread and wait for it (at most a second). */
    private fun onGl(block: () -> Unit) {
        if (android.os.Looper.myLooper() == thread.looper) { block(); return }
        val done = java.util.concurrent.CountDownLatch(1)
        if (!handler.post { try { block() } finally { done.countDown() } }) return
        done.await(1, java.util.concurrent.TimeUnit.SECONDS)
    }

    /** Also draw into `output` (a view's surface), under `key`. Returns once it's set up. */
    fun addOutput(key: String, output: Surface) = onGl {
        if (released || config == null) return@onGl
        removeNow(key)
        val es = EGL14.eglCreateWindowSurface(display, config, output, intArrayOf(EGL14.EGL_NONE), 0)
        if (es == EGL14.EGL_NO_SURFACE) { Log.w(TAG, "extra output failed"); return@onGl }
        extras[key] = Extra(es)
        draw(redrawOnly = true)
    }

    /** Stop drawing into `key`'s output (before its surface goes). Returns once it's let go. */
    fun removeOutput(key: String) = onGl { if (!released) removeNow(key) }

    private fun removeNow(key: String) {
        val e = extras.remove(key) ?: return
        EGL14.eglMakeCurrent(display, surface, surface, context)
        EGL14.eglDestroySurface(display, e.surface)
    }

    /**
     * What `key`'s output shows: the part of the frame (`crop` as [setCrop]: s0, s1, t0, t1; null, both lenses side by
     * side) and where (as [setTarget]). An output isn't drawn until this says where.
     */
    fun setOutputView(key: String, crop: FloatArray?, x: Float, y: Float, w: Float, h: Float, viewW: Float, viewH: Float) {
        val e = extras[key] ?: return
        if (viewW <= 0f || viewH <= 0f) return
        val c = crop?.copyOf()
        val t = floatArrayOf(x / viewW, y / viewH, w / viewW, h / viewH)
        if (java.util.Arrays.equals(e.crop, c) && e.target?.contentEquals(t) == true) return
        e.crop = c
        e.target = t
        requestRedraw()
    }

    /**
     * Instead of the two-lens split: show only this part of the frame (s0, s1, t0, t1 in texture space, t=1 at
     * the top) across the whole output. Used for deep zoom, where scaling the view itself would make a layer
     * bigger than the display compositor can handle (it goes black).
     */
    @Volatile private var crop: FloatArray? = null

    fun setCrop(s0: Float, s1: Float, t0: Float, t1: Float) {
        val c = crop
        if (c != null && c[0] == s0 && c[1] == s1 && c[2] == t0 && c[3] == t1) return
        crop = floatArrayOf(s0, s1, t0, t1)
        requestRedraw()
    }

    private val redrawPending = java.util.concurrent.atomic.AtomicBoolean(false)

    /** Redraw the current frame with the latest crop/target; any number of calls before it runs make one draw. */
    private fun requestRedraw() {
        if (redrawPending.compareAndSet(false, true)) handler.post { redrawPending.set(false); if (!released) draw(redrawOnly = true) }
    }

    /**
     * Where on the output the picture goes (px, top-left origin); the rest is black. Null = the whole output.
     * Lets the surface fill the screen while the picture is fitted, pulled or bounced inside it.
     */
    @Volatile private var target: FloatArray? = null

    /**
     * The picture's rectangle within a view of `viewW` x `viewH`, kept as fractions: whatever size the drawing
     * buffer has at that moment (it lags the view while the window resizes, e.g. folding), the picture keeps its
     * shape instead of stretching.
     */
    fun setTarget(x: Float, y: Float, w: Float, h: Float, viewW: Float, viewH: Float) {
        if (viewW <= 0f || viewH <= 0f) return
        val n = floatArrayOf(x / viewW, y / viewH, w / viewW, h / viewH)
        val t = target
        if (t != null && t.contentEquals(n)) return
        target = n
        requestRedraw()
    }

    /** Where the decoder should render. Valid once the constructor returns. */
    lateinit var input: Surface
        private set

    /** False when GL setup failed (then there's no [input]; show the video on the view's own surface). */
    val ok: Boolean get() = ::input.isInitialized

    init {
        val ready = java.util.concurrent.CountDownLatch(1)
        handler.post {
            try { setUp(output) } catch (e: Exception) { Log.e(TAG, "GL setup failed", e) }
            ready.countDown()
        }
        ready.await()
    }

    fun setSize(w: Int, h: Int) {
        width = maxOf(1, w)
        height = maxOf(1, h)
        handler.post { if (!released) draw(redrawOnly = true) }
    }

    fun release() {
        handler.post {
            released = true
            texture?.release()
            if (::input.isInitialized) input.release()
            if (program != 0) GLES20.glDeleteProgram(program)
            if (display != EGL14.EGL_NO_DISPLAY) {
                EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
                for (e in extras.values) EGL14.eglDestroySurface(display, e.surface)
                extras.clear()
                EGL14.eglDestroySurface(display, surface)
                EGL14.eglDestroyContext(display, context)
                EGL14.eglTerminate(display)
            }
            thread.quitSafely()
        }
    }

    private fun setUp(output: Surface) {
        display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
        val v = IntArray(2)
        EGL14.eglInitialize(display, v, 0, v, 1)
        val attrs = intArrayOf(
            EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8,
            EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT, EGL14.EGL_SURFACE_TYPE, EGL14.EGL_WINDOW_BIT, EGL14.EGL_NONE,
        )
        val configs = arrayOfNulls<EGLConfig>(1)
        val n = IntArray(1)
        EGL14.eglChooseConfig(display, attrs, 0, configs, 0, 1, n, 0)
        config = configs[0]
        context = EGL14.eglCreateContext(display, configs[0], EGL14.EGL_NO_CONTEXT, intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE), 0)
        surface = EGL14.eglCreateWindowSurface(display, configs[0], output, intArrayOf(EGL14.EGL_NONE), 0)
        EGL14.eglMakeCurrent(display, surface, surface, context)
        EGL14.eglSwapInterval(display, 0) // presentation times decide when frames show, not swap blocking

        program = link(VERTEX, FRAGMENT)
        val t = IntArray(1)
        GLES20.glGenTextures(1, t, 0)
        tex = t[0]
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, tex)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_CLAMP_TO_EDGE)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_T, GLES20.GL_CLAMP_TO_EDGE)
        val st = SurfaceTexture(tex)
        st.setOnFrameAvailableListener({ if (!released) draw(redrawOnly = false) }, handler)
        texture = st
        input = Surface(st)
    }

    private var haveFrame = false

    private fun draw(redrawOnly: Boolean) {
        val st = texture ?: return
        if (!redrawOnly) {
            st.updateTexImage()
            haveFrame = true
        }
        if (!haveFrame) return
        st.getTransformMatrix(matrix)
        render(surface, crop, target, primary = true)
        EGL14.eglSwapBuffers(display, surface)
        if (extras.isEmpty()) return
        for (e in extras.values) {
            if (e.target == null || !EGL14.eglMakeCurrent(display, e.surface, e.surface, context)) continue
            EGL14.eglSwapInterval(display, 0)
            render(e.surface, e.crop, e.target, primary = false)
            EGL14.eglSwapBuffers(display, e.surface)
        }
        EGL14.eglMakeCurrent(display, surface, surface, context)
    }

    /** One output: cleared, then the picture (the crop, or both lenses side by side) in its target. */
    private fun render(out: EGLSurface, c: FloatArray?, t: FloatArray?, primary: Boolean) {
        // The buffer's real size right now (follows the window, which can be mid-resize).
        val q = query
        var width = if (primary) this.width else 1
        var height = if (primary) this.height else 1
        if (EGL14.eglQuerySurface(display, out, EGL14.EGL_WIDTH, q, 0) && q[0] > 0) width = q[0]
        if (EGL14.eglQuerySurface(display, out, EGL14.EGL_HEIGHT, q, 0) && q[0] > 0) height = q[0]
        if (primary) { this.width = width; this.height = height }
        GLES20.glViewport(0, 0, width, height)
        GLES20.glClearColor(0f, 0f, 0f, 1f)
        GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT)
        GLES20.glUseProgram(program)
        GLES20.glActiveTexture(GLES20.GL_TEXTURE0)
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, tex)
        if (uTexLoc < 0) { uTexLoc = GLES20.glGetUniformLocation(program, "uTex"); aPosLoc = GLES20.glGetAttribLocation(program, "aPos"); aUvLoc = GLES20.glGetAttribLocation(program, "aUv") }
        GLES20.glUniformMatrix4fv(uTexLoc, 1, false, matrix, 0)
        // The picture's rectangle in GL viewport terms (bottom-left origin).
        val px = if (t != null) (t[0] * width).toInt() else 0
        val pw = if (t != null) (t[2] * width).toInt() else width
        val ph = if (t != null) (t[3] * height).toInt() else height
        val py = if (t != null) ((1f - t[1] - t[3]) * height).toInt() else 0
        if (c != null) quad(px, py, pw, ph, c[2], c[3], c[0], c[1])
        else {
            val half = pw / 2
            // In texture space t=1 is the top of the picture: the top lens is t 0.5..1, the bottom lens 0..0.5.
            quad(px, py, half, ph, 0.5f, 1f)
            quad(px + half, py, pw - half, ph, 0f, 0.5f)
        }
        // No presentation timestamp: the decoder hands each frame over at its display time, so everything here is
        // shown on the next vsync. (Future-stamped frames made the display queue hold back the redraws behind them,
        // which made panning choppy.)
    }

    /**
     * The frame on screen at full size as a picture: rows `t0`..`t1` of it (texture space, t=1 at the top; 0..1 is the
     * whole frame, 0.5..1 the top lens of a stacked dual-lens frame), `w` x `h` pixels. `done` gets it (null when
     * there's no frame yet or GL failed), on the renderer's thread.
     */
    fun capture(t0: Float, t1: Float, w: Int, h: Int, done: (android.graphics.Bitmap?) -> Unit) {
        val posted = handler.post {
            val bmp = try { if (released || !haveFrame || w <= 0 || h <= 0) null else readFrame(t0, t1, w, h) } catch (e: Exception) { Log.w(TAG, "capture failed", e); null }
            done(bmp)
        }
        if (!posted) done(null)
    }

    private fun readFrame(t0: Float, t1: Float, w: Int, h: Int): android.graphics.Bitmap? {
        val st = texture ?: return null
        val fb = IntArray(1)
        val tx = IntArray(1)
        GLES20.glGenFramebuffers(1, fb, 0)
        GLES20.glGenTextures(1, tx, 0)
        try {
            GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, tx[0])
            GLES20.glTexImage2D(GLES20.GL_TEXTURE_2D, 0, GLES20.GL_RGBA, w, h, 0, GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, null)
            GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, fb[0])
            GLES20.glFramebufferTexture2D(GLES20.GL_FRAMEBUFFER, GLES20.GL_COLOR_ATTACHMENT0, GLES20.GL_TEXTURE_2D, tx[0], 0)
            if (GLES20.glCheckFramebufferStatus(GLES20.GL_FRAMEBUFFER) != GLES20.GL_FRAMEBUFFER_COMPLETE) return null
            st.getTransformMatrix(matrix)
            GLES20.glUseProgram(program)
            GLES20.glActiveTexture(GLES20.GL_TEXTURE0)
            GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, tex)
            if (uTexLoc < 0) { uTexLoc = GLES20.glGetUniformLocation(program, "uTex"); aPosLoc = GLES20.glGetAttribLocation(program, "aPos"); aUvLoc = GLES20.glGetAttribLocation(program, "aUv") }
            GLES20.glUniformMatrix4fv(uTexLoc, 1, false, matrix, 0)
            quad(0, 0, w, h, t0, t1)
            val buf = ByteBuffer.allocateDirect(w * h * 4).order(ByteOrder.nativeOrder())
            GLES20.glReadPixels(0, 0, w, h, GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, buf)
            // GL's rows run bottom-up.
            val row = w * 4
            val flipped = ByteBuffer.allocate(w * h * 4)
            val line = ByteArray(row)
            for (y in h - 1 downTo 0) {
                buf.position(y * row)
                buf.get(line)
                flipped.put(line)
            }
            flipped.rewind()
            return android.graphics.Bitmap.createBitmap(w, h, android.graphics.Bitmap.Config.ARGB_8888).apply { copyPixelsFromBuffer(flipped) }
        } finally {
            GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, 0)
            GLES20.glDeleteFramebuffers(1, fb, 0)
            GLES20.glDeleteTextures(1, tx, 0)
        }
    }

    // Looked up once (the program never changes), and scratch arrays reused: draw runs for every frame.
    private val query = IntArray(1)
    private val uvScratch = FloatArray(8)
    private var uTexLoc = -1
    private var aPosLoc = -1
    private var aUvLoc = -1

    private val pos: FloatBuffer = floats(-1f, -1f, 1f, -1f, -1f, 1f, 1f, 1f)
    private val uv: FloatBuffer = ByteBuffer.allocateDirect(8 * 4).order(ByteOrder.nativeOrder()).asFloatBuffer()

    private fun quad(x: Int, y: Int, w: Int, h: Int, t0: Float, t1: Float, s0: Float = 0f, s1: Float = 1f) {
        GLES20.glViewport(x, y, w, h)
        uv.clear()
        val a = uvScratch
        a[0] = s0; a[1] = t0; a[2] = s1; a[3] = t0; a[4] = s0; a[5] = t1; a[6] = s1; a[7] = t1
        uv.put(a).position(0)
        val aPos = aPosLoc
        val aUv = aUvLoc
        GLES20.glEnableVertexAttribArray(aPos)
        GLES20.glVertexAttribPointer(aPos, 2, GLES20.GL_FLOAT, false, 0, pos)
        GLES20.glEnableVertexAttribArray(aUv)
        GLES20.glVertexAttribPointer(aUv, 2, GLES20.GL_FLOAT, false, 0, uv)
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
    }

    private companion object {
        const val TAG = "SplitRenderer"
        const val VERTEX = """
            attribute vec4 aPos;
            attribute vec4 aUv;
            uniform mat4 uTex;
            varying vec2 vUv;
            void main() { gl_Position = aPos; vUv = (uTex * aUv).xy; }
        """
        const val FRAGMENT = """
            #extension GL_OES_EGL_image_external : require
            precision mediump float;
            varying vec2 vUv;
            uniform samplerExternalOES sTex;
            void main() { gl_FragColor = texture2D(sTex, vUv); }
        """

        fun floats(vararg f: Float): FloatBuffer =
            ByteBuffer.allocateDirect(f.size * 4).order(ByteOrder.nativeOrder()).asFloatBuffer().apply { put(f).position(0) }

        fun compile(type: Int, src: String): Int {
            val s = GLES20.glCreateShader(type)
            GLES20.glShaderSource(s, src)
            GLES20.glCompileShader(s)
            val ok = IntArray(1)
            GLES20.glGetShaderiv(s, GLES20.GL_COMPILE_STATUS, ok, 0)
            if (ok[0] == 0) throw IllegalStateException("shader: " + GLES20.glGetShaderInfoLog(s))
            return s
        }

        fun link(vs: String, fs: String): Int {
            val p = GLES20.glCreateProgram()
            GLES20.glAttachShader(p, compile(GLES20.GL_VERTEX_SHADER, vs))
            GLES20.glAttachShader(p, compile(GLES20.GL_FRAGMENT_SHADER, fs))
            GLES20.glLinkProgram(p)
            return p
        }
    }
}
