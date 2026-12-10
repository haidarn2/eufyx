package dev.eufyfix.app.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class GridLayoutTest {
    private val wide = 16f / 9f
    private val s4 = 1280f / 1440f

    private fun check(cells: List<Cell>, w: Float, h: Float) {
        for (c in cells) assertTrue("inside: $c", c.x >= -0.01f && c.y >= -0.01f && c.x + c.w <= w + 0.01f && c.y + c.h <= h + 0.01f)
        for (i in cells.indices) for (j in i + 1 until cells.size) {
            val a = cells[i]; val b = cells[j]
            val overlap = a.x < b.x + b.w - 0.01f && b.x < a.x + a.w - 0.01f && a.y < b.y + b.h - 0.01f && b.y < a.y + a.h - 0.01f
            assertTrue("no overlap: $a $b", !overlap)
        }
    }

    private fun fill(cells: List<Cell>, w: Float, h: Float) = cells.sumOf { it.w.toDouble() * it.h } / (w * h)

    @Test fun sixTilesInside() {
        val aspects = listOf(s4, wide, wide, wide, wide, wide)
        val cells = GridLayout.arrange(aspects, listOf(true, false, false, false, false, false), 1080f, 2000f, 0f)
        check(cells, 1080f, 2000f)
        assertEquals(6, cells.size)
    }

    @Test fun fourWideOnAPortraitPhoneFillWell() {
        val cells = GridLayout.arrange(List(4) { wide }, List(4) { false }, 1080f, 2100f, 8f)
        check(cells, 1080f, 2100f)
        assertTrue("fill ${fill(cells, 1080f, 2100f)}", fill(cells, 1080f, 2100f) > 0.5)
    }

    @Test fun ptzBesideFixedOnALandscapeScreen() {
        val cells = GridLayout.arrange(listOf(wide, s4, wide, wide, wide), listOf(false, true, false, false, false), 2400f, 1080f, 8f)
        check(cells, 2400f, 1080f)
        assertTrue("fill ${fill(cells, 2400f, 1080f)}", fill(cells, 2400f, 1080f) > 0.6)
    }

    @Test fun eightTiles() {
        val cells = GridLayout.arrange(listOf(s4) + List(7) { wide }, listOf(true) + List(7) { false }, 1080f, 2100f, 8f)
        assertEquals(8, cells.size)
        check(cells, 1080f, 2100f)
    }
}

class GridOrderTest {
    private val cams = listOf("A" to false, "S4" to true, "B" to false)

    @Test fun followsTheCameras() {
        // A dual-lens camera is always its two lenses.
        assertEquals(listOf("A", "S4:wide", "S4:ptz", "B"), GridOrder.fit(cams, emptyList()))
        assertEquals(GridOrder.default(cams), GridOrder.fit(cams, emptyList()))
        // Saved order kept; a camera no longer shown dropped; a new one added at the end.
        assertEquals(listOf("B", "A", "S4:wide", "S4:ptz"), GridOrder.fit(cams, listOf("B", "GONE", "A")))
        // Lenses kept where they were; one listed alone gets the other next to it.
        assertEquals(listOf("S4:ptz", "A", "S4:wide", "B"), GridOrder.fit(cams, listOf("S4:ptz", "A", "S4:wide", "B")))
        assertEquals(listOf("S4:ptz", "S4:wide", "A", "B"), GridOrder.fit(cams, listOf("S4:ptz", "A")))
        // Listed whole (an older layout): its two lenses there. A lens of a single-lens camera means the camera.
        assertEquals(listOf("B", "S4:wide", "S4:ptz", "A"), GridOrder.fit(cams, listOf("B", "S4", "A:ptz")))
        assertEquals(listOf("S4:wide", "S4:ptz", "A", "B"), GridOrder.fit(cams, listOf("S4", "S4:wide", "A")))
    }

    @Test fun bigBlockFromAnOlderLayout() {
        // A dual-lens camera saved in the big block whole is its PTZ lens there; the rest stay as they are.
        assertEquals(listOf("S4:ptz", "B"), GridOrder.bigFit(cams, listOf("S4", "B")))
        assertEquals(listOf("S4:wide", "A"), GridOrder.bigFit(cams, listOf("S4:wide", "A")))
        assertEquals(listOf("S4:ptz"), GridOrder.bigFit(cams, listOf("S4", "S4:ptz")))
    }
}
