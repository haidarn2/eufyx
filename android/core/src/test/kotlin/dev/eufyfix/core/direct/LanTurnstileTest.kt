package dev.eufyfix.core.direct

import dev.eufyfix.core.direct.LanTurnstile.Kind
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.InetSocketAddress

/** Our sessions to a station take turns at the LAN lookup: one at a time, live first, never stuck. */
class LanTurnstileTest {
    private val t0 = 1_000_000_000L
    private fun ms(n: Long) = t0 + n * 1_000_000L

    @Test fun oneAtATimeUntilAnswered() {
        val g = LanTurnstile()
        val a = g.join(Kind.MEDIA); val b = g.join(Kind.MEDIA); val c = g.join(Kind.MEDIA)
        assertTrue(a.mayLook(ms(0)))
        assertFalse(b.mayLook(ms(0)))
        assertFalse(c.mayLook(ms(0)))
        assertTrue(a.mayLook(ms(10)) && !b.mayLook(ms(10)) && !c.mayLook(ms(10)))
        a.done()
        // The first made goes next.
        assertFalse(c.mayLook(ms(20)))
        assertTrue(b.mayLook(ms(20)))
        b.done()
        assertTrue(c.mayLook(ms(30)))
    }

    @Test fun liveFirstThenControlThenSpare() {
        val g = LanTurnstile()
        val first = g.join(Kind.MEDIA)
        assertTrue(first.mayLook(ms(0)))
        // Waiting behind it, in the order they arrived: spare, control, live.
        val spare = g.join(Kind.SPARE); val ctl = g.join(Kind.CONTROL); val live = g.join(Kind.MEDIA)
        for (t in listOf(10L, 30L, 50L)) assertTrue(!spare.mayLook(ms(t)) && !ctl.mayLook(ms(t)) && !live.mayLook(ms(t)))
        first.done()
        assertTrue(!spare.mayLook(ms(60)) && !ctl.mayLook(ms(60)))
        assertTrue(live.mayLook(ms(60)))
        live.done()
        assertFalse(spare.mayLook(ms(70)))
        assertTrue(ctl.mayLook(ms(70)))
        ctl.done()
        assertTrue(spare.mayLook(ms(80)))
    }

    @Test fun liveStartedAlongsideControlGoesFirst() {
        var g = LanTurnstile()
        var ctl = g.join(Kind.CONTROL)
        val live = g.join(Kind.MEDIA)
        // The control session asks a moment sooner, but waits out the grace for a live view.
        assertFalse(ctl.mayLook(ms(0)))
        assertTrue(live.mayLook(ms(1)))
        assertFalse(ctl.mayLook(ms(30)))
        live.done()
        assertTrue(ctl.mayLook(ms(40)))
        // Alone, it waits only the grace.
        g = LanTurnstile()
        ctl = g.join(Kind.CONTROL)
        assertFalse(ctl.mayLook(ms(0)) || ctl.mayLook(ms(10)))
        assertTrue(ctl.mayLook(ms(20)))
    }

    @Test fun aTurnIsHeldAtMostMaxHold() {
        val g = LanTurnstile()
        val a = g.join(Kind.MEDIA); val b = g.join(Kind.MEDIA)
        val hold = LanTurnstile.MAX_HOLD_NS / 1_000_000L
        assertTrue(a.mayLook(ms(0)))
        var t = 10L
        while (t < hold) { assertTrue(a.mayLook(ms(t)) && !b.mayLook(ms(t))); t += 10 }
        assertFalse(a.mayLook(ms(hold)))
        assertTrue(b.mayLook(ms(hold + 5)))
        // The first waits behind it now, and gets the turn back once it's done.
        assertFalse(a.mayLook(ms(hold + 10)))
        b.done()
        assertTrue(a.mayLook(ms(hold + 20)))
        // Alone, it keeps it.
        assertTrue(a.mayLook(ms(3 * hold)))
    }

    @Test fun aSessionThatStopsAskingLosesItsTurnAndPlace() {
        val g = LanTurnstile()
        val a = g.join(Kind.MEDIA); val b = g.join(Kind.MEDIA); val c = g.join(Kind.MEDIA)
        assertTrue(a.mayLook(ms(0)))
        assertFalse(b.mayLook(ms(1)))
        assertFalse(c.mayLook(ms(2)))
        // a and b go quiet (connected without saying so, or gone): c doesn't wait out MAX_HOLD.
        assertFalse(c.mayLook(ms(200)))
        assertTrue(c.mayLook(ms(300)))
    }

    @Test fun leavingFreesTheTurnAndThePort() {
        val g = LanTurnstile()
        val a = g.join(Kind.CONTROL); val b = g.join(Kind.MEDIA)
        assertTrue(b.mayLook(ms(0)))
        assertFalse(a.mayLook(ms(30)))
        assertFalse(a.mayLook(ms(50)))
        b.leave()
        assertTrue(a.mayLook(ms(60)))
        val port = InetSocketAddress("192.168.1.2", 20000)
        assertTrue(a.claim(port))
        assertTrue("a session may name its own port again", a.claim(port))
        val c = g.join(Kind.MEDIA)
        assertFalse("a port another session has", c.claim(port))
        assertTrue(c.claim(InetSocketAddress("192.168.1.2", 20001)))
        a.leave()
        assertTrue(b.claim(port))
    }
}
