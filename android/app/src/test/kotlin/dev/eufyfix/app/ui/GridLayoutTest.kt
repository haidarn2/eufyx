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
