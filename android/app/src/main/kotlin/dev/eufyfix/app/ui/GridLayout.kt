package dev.eufyfix.app.ui

/** A tile's place in the grid, in the same units as the area given to [GridLayout.arrange]. */
data class Cell(val x: Float, val y: Float, val w: Float, val h: Float)

/**
 * Best-fit placement for live tiles that each keep their own shape (width / height of the picture): no cropping and
 * no bars inside a tile. Tiles go in rows (or columns) sized so each row fills its width exactly; PTZ cameras are kept
 * together in their own block beside or above the fixed ones when that fits better. Of every arrangement tried
 * (each way of splitting the tiles into rows, into columns, and the two blocks side by side or stacked) the one that
 * shows the most picture wins, with a nudge against one tile ending up much smaller than the rest.
 */
object GridLayout {
    private sealed class Node { abstract val aspect: Double }
    private class Leaf(val i: Int, override val aspect: Double) : Node()
    /** Kids side by side (all the same height), or stacked (all the same width). */
    private class Stack(val across: Boolean, val kids: List<Node>) : Node() {
        override val aspect = if (across) kids.sumOf { it.aspect } else 1.0 / kids.sumOf { 1.0 / it.aspect }
    }

    /**
     * Cells for tiles of `aspects[i]` (width / height) in a `width` x `height` area, `gap` apart, centred.
     * `ptz[i]`: a PTZ camera (kept with the other PTZ ones). Order within each kind follows the input.
     */
    fun arrange(aspects: List<Float>, ptz: List<Boolean>, width: Float, height: Float, gap: Float): List<Cell> {
        val n = aspects.size
        if (n == 0 || width <= 0f || height <= 0f) return emptyList()
        val leaves = aspects.mapIndexed { i, a -> Leaf(i, a.toDouble().coerceIn(0.2, 5.0)) }
        val fixed = leaves.filter { !ptz.getOrElse(it.i) { false } }
        val moving = leaves.filter { ptz.getOrElse(it.i) { false } }
        val tries = ArrayList<Node>()
        val all = moving + fixed
        // With both kinds, the PTZ cameras always get their own block (never squeezed into a row of fixed ones).
        if (moving.isEmpty() || fixed.isEmpty()) tries += splits(all)
        else {
            val mine = splits(moving)
            for (f in splits(fixed)) for (m in mine) {
                tries += Stack(true, listOf(m, f))
                tries += Stack(false, listOf(m, f))
            }
            // The PTZ block with a few fixed cameras beside it (filling its row or column), the rest after.
            for (k in 1 until fixed.size) {
                val tail = splits(fixed.drop(k))
                for (h in splits(fixed.take(k))) for (m in mine) for (t in tail) {
                    tries += Stack(false, listOf(Stack(true, listOf(m, h)), t))
                    tries += Stack(true, listOf(Stack(false, listOf(m, h)), t))
                }
            }
        }
        val order = all.map { it.i }
        val candidates = tries.map { place(it, n, width, height, gap) } + uniform(order, n, width, height, gap)
        val shapes = leaves.map { it.aspect }
        val isPtz = List(n) { ptz.getOrElse(it) { false } }
        return candidates.maxBy { score(it, shapes, isPtz) }
    }

    /** Plain grids (c columns, equal cells, PTZ cameras first), each picture fitted inside its cell. */
    private fun uniform(order: List<Int>, n: Int, width: Float, height: Float, gap: Float): List<List<Cell>> = (1..n).map { cols ->
        val rows = (n + cols - 1) / cols
        val cw = width / cols
        val ch = height / rows
        val cells = arrayOfNulls<Cell>(n)
        for ((k, i) in order.withIndex()) {
            val r = k / cols
            // A short last row is centred.
            val inRow = if (r == rows - 1) n - r * cols else cols
            val x0 = (width - inRow * cw) / 2
            cells[i] = Cell(x0 + (k % cols) * cw + gap / 2, r * ch + gap / 2, cw - gap, ch - gap)
        }
        cells.map { it!! }
    }

    /** Every way of splitting `xs` (in order) into rows, and into columns. */
    private fun splits(xs: List<Node>): List<Node> {
        if (xs.size == 1) return xs
        val out = ArrayList<Node>()
        for (mask in 0 until (1 shl (xs.size - 1))) {
            val groups = ArrayList<List<Node>>()
            var cur = ArrayList<Node>().apply { add(xs[0]) }
            for (k in 1 until xs.size) {
                if (mask and (1 shl (k - 1)) != 0) { groups += cur; cur = ArrayList() }
                cur += xs[k]
            }
            groups += cur
            fun one(g: List<Node>, across: Boolean) = if (g.size == 1) g[0] else Stack(across, g)
            out += one(groups.map { one(it, true) }, false) // rows
            out += one(groups.map { one(it, false) }, true) // columns
        }
        return out
    }

    private fun place(root: Node, n: Int, width: Float, height: Float, gap: Float): List<Cell> {
        val a = root.aspect
        val (w, h) = if (a > width / height) width.toDouble() to width / a else height * a to height.toDouble()
        val cells = arrayOfNulls<Cell>(n)
        fun go(node: Node, x: Double, y: Double, w: Double, h: Double) {
            when (node) {
                is Leaf -> cells[node.i] = Cell((x + gap / 2).toFloat(), (y + gap / 2).toFloat(), (w - gap).toFloat().coerceAtLeast(1f), (h - gap).toFloat().coerceAtLeast(1f))
                is Stack -> if (node.across) {
                    var cx = x
                    for (k in node.kids) { val kw = w * k.aspect / node.kids.sumOf { it.aspect }; go(k, cx, y, kw, h); cx += kw }
                } else {
                    var cy = y
                    val inv = node.kids.sumOf { 1.0 / it.aspect }
                    for (k in node.kids) { val kh = h * (1.0 / k.aspect) / inv; go(k, x, cy, w, kh); cy += kh }
                }
            }
        }
        go(root, (width - w) / 2, (height - h) / 2, w, h)
        return cells.map { it!! }
    }

    /**
     * Picture shown (each picture fitted in its cell), less for uneven fixed cameras (smallest against largest) and
     * for a PTZ camera smaller than the fixed ones' average (a bigger one is fine: it is the one that moves).
     */
    private fun score(cells: List<Cell>, shapes: List<Double>, ptz: List<Boolean>): Double {
        val areas = cells.mapIndexed { i, c ->
            val a = shapes[i]
            if (c.w / c.h > a) c.h.toDouble() * c.h * a else c.w.toDouble() * c.w / a
        }
        val fixed = areas.filterIndexed { i, _ -> !ptz[i] }
        val moving = areas.filterIndexed { i, _ -> ptz[i] }
        val even = if (fixed.size > 1) fixed.min() / fixed.max() else 1.0
        val ptzOk = if (moving.isNotEmpty() && fixed.isNotEmpty()) minOf(1.0, moving.min() / fixed.average()) else 1.0
        // ...and for fixed ones dwarfed by it: the PTZ camera may be up to about three times a fixed one.
        val notDwarfed = if (moving.isNotEmpty() && fixed.isNotEmpty()) minOf(1.0, 3 * fixed.min() / moving.max()) else 1.0
        return areas.sum() * Math.pow(even, 0.15) * Math.pow(ptzOk, 0.6) * Math.pow(notDwarfed, 0.5)
    }
}

/**
 * The live grid's layout as tile keys in order: "SN" a camera, "SN:wide" / "SN:ptz" one lens of a dual-lens camera
 * (always shown as its two lenses, both tiles from its one stream).
 */
object GridOrder {
    fun snOf(key: String) = key.substringBefore(':')
    fun partOf(key: String): String? = key.substringAfter(':', "").takeIf { it == "wide" || it == "ptz" }

    /** A camera's tiles: a dual-lens camera's two lenses, else the camera. */
    private fun tilesOf(sn: String, dual: Boolean) = if (dual) listOf("$sn:wide", "$sn:ptz") else listOf(sn)

    /** The default: the cameras' order. */
    fun default(cams: List<Pair<String, Boolean>>) = cams.flatMap { (sn, dual) -> tilesOf(sn, dual) }

    /**
     * `from` (a saved or working layout) fitted to these cameras (serial, dual-lens): those gone are dropped, a
     * dual-lens camera listed whole (as layouts saved before lenses were always apart have it) becomes its two lenses
     * there, a lens listed without its other one gets it next to it, and cameras not listed are added at the end.
     */
    fun fit(cams: List<Pair<String, Boolean>>, from: List<String>): List<String> {
        val out = mutableListOf<String>()
        for (k in from) {
            val sn = snOf(k)
            val cam = cams.firstOrNull { it.first == sn } ?: continue
            val keys = if (cam.second && partOf(k) != null) listOf(k) else tilesOf(sn, cam.second)
            for (t in keys) if (t !in out) out += t
        }
        var i = 0
        while (i < out.size) {
            partOf(out[i])?.let { p ->
                val other = "${snOf(out[i])}:${if (p == "wide") "ptz" else "wide"}"
                if (other !in out) out.add(i + 1, other)
            }
            i++
        }
        for ((sn, dual) in cams) if (out.none { snOf(it) == sn }) out += tilesOf(sn, dual)
        return out
    }

    /**
     * The big block's tiles `big` (saved or working) for these cameras: a dual-lens camera listed whole (saved before
     * lenses were always apart) is its PTZ lens there.
     */
    fun bigFit(cams: List<Pair<String, Boolean>>, big: List<String>): List<String> =
        big.map { k -> if (partOf(k) == null && cams.any { it.first == k && it.second }) "$k:ptz" else k }.distinct()
}
