//! Our sessions to one station take turns at the LAN lookup (Kotlin `LanTurnstile.kt`).
//!
//! A HomeBase 3 gives LOCAL_LOOKUPs that arrive in the same millisecond the same session port, and only one session
//! can have it: the others answered it with P2P_RDY, heard nothing, fell back to CHECK_CAM after 500 ms and looked
//! up again, often colliding again (a grid of four ready at 0.1, 1.7 and 2.2 s; a player's control session once at
//! 7.6 s). It also seems to leave further lookups unanswered for ~0.5 s after answering one (inferred from log
//! timing, not probed). So one session at a time sends LAN lookups to a station, until it has its answer; live views
//! go first, then the control session, then the spare. Only the LAN lookup waits its turn: the cloud lookup, the
//! punch and the relay never do, so away from home nothing is slower.
//!
//! The turn is never kept by a session that stopped asking (connected another way, closed, its pump gone), nor held
//! longer than [`MAX_HOLD`] while others wait (a station that doesn't answer on this network).
//!
//! As a backstop, each session claims the port its lookup answer names: an answer naming a port another of ours
//! already claimed is ignored (the session keeps looking) instead of being answered.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Which kind of session asks: earlier kinds go first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TurnKind { Media, Control, Spare }

/// The longest a session keeps the turn while others wait: the station's quiet time after an answer (~0.5 s) plus a
/// lookup interval (100 ms), with room to spare.
pub(crate) const MAX_HOLD: Duration = Duration::from_millis(800);
/// A session that hasn't asked for this long has stopped looking (the pump asks every 10–20 ms while it looks).
const GONE_AFTER: Duration = Duration::from_millis(250);
/// A control session or spare waits this long before taking a free turn, so a live view started alongside it (the
/// player opened with no control session yet) goes first.
const JOIN_GRACE: Duration = Duration::from_millis(20);

struct Entry { id: u64, kind: TurnKind, order: u64, joined: Instant, asked: Instant }
struct Holder { e: Entry, since: Instant }

#[derive(Default)]
struct Line { holder: Option<Holder>, waiting: Vec<Entry>, claims: HashMap<u64, SocketAddr> }

/// One station's turnstile, shared by all our sessions to it.
#[derive(Default)]
pub(crate) struct LanTurnstile { line: Mutex<Line>, next: AtomicU64 }

/// One session's place at a station's turnstile.
pub(crate) struct LanTurn { gate: Arc<LanTurnstile>, id: u64, kind: TurnKind }

impl LanTurnstile {
    /// A place for a new session. Its number orders it among sessions of the same kind (first made, first served).
    pub fn join(self: &Arc<Self>, kind: TurnKind) -> LanTurn {
        LanTurn { gate: self.clone(), id: self.next.fetch_add(1, Ordering::Relaxed), kind }
    }

    fn may_look(&self, id: u64, kind: TurnKind, now: Instant) -> bool {
        let mut g = self.line.lock().unwrap();
        let l = &mut *g;
        match l.holder.as_mut() {
            Some(h) if h.e.id == id => h.e.asked = now,
            _ => match l.waiting.iter_mut().find(|e| e.id == id) {
                Some(e) => e.asked = now,
                None => l.waiting.push(Entry { id, kind, order: id, joined: now, asked: now }),
            },
        }
        if let Some(h) = &l.holder {
            if now.duration_since(h.since) < MAX_HOLD && now.duration_since(h.e.asked) < GONE_AFTER { return h.e.id == id; }
            // Held too long: back in line, behind the others of its kind. Stopped asking: let go.
            let h = l.holder.take().unwrap();
            if now.duration_since(h.e.asked) < GONE_AFTER {
                l.waiting.push(Entry { order: self.next.fetch_add(1, Ordering::Relaxed), ..h.e });
            }
        }
        l.waiting.retain(|e| now.duration_since(e.asked) < GONE_AFTER);
        let ready = |e: &Entry| e.kind == TurnKind::Media || now.duration_since(e.joined) >= JOIN_GRACE;
        let Some(i) = l.waiting.iter().enumerate().filter(|(_, e)| ready(e)).min_by_key(|(_, e)| (e.kind, e.order)).map(|(i, _)| i) else { return false };
        let e = l.waiting.swap_remove(i);
        let mine = e.id == id;
        l.holder = Some(Holder { e, since: now });
        mine
    }

    fn done(&self, id: u64) {
        let mut l = self.line.lock().unwrap();
        if l.holder.as_ref().is_some_and(|h| h.e.id == id) { l.holder = None; }
        l.waiting.retain(|e| e.id != id);
    }

    fn claim(&self, id: u64, addr: SocketAddr) -> bool {
        let mut l = self.line.lock().unwrap();
        if l.claims.iter().any(|(k, a)| *k != id && *a == addr) { return false; }
        l.claims.insert(id, addr);
        true
    }

    fn leave(&self, id: u64) {
        self.done(id);
        self.line.lock().unwrap().claims.remove(&id);
    }
}

impl LanTurn {
    /// Whether this session may send its LAN lookups now. Asked on every timer tick while it looks: the first ask
    /// puts it in line, and one that stops asking loses its place.
    pub fn may_look(&self, now: Instant) -> bool { self.gate.may_look(self.id, self.kind, now) }
    /// It has its answer, or connected another way: the next session's turn.
    pub fn done(&self) { self.gate.done(self.id) }
    /// Take the station port a lookup answer named; false when another of our sessions already has it.
    pub fn claim(&self, addr: SocketAddr) -> bool { self.gate.claim(self.id, addr) }
    /// The session closed: its turn, its place in line and its port go.
    pub fn leave(&self) { self.gate.leave(self.id) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(t0: Instant, n: u64) -> Instant { t0 + Duration::from_millis(n) }

    #[test]
    fn one_at_a_time_until_answered() {
        let g = Arc::new(LanTurnstile::default());
        let (a, b, c) = (g.join(TurnKind::Media), g.join(TurnKind::Media), g.join(TurnKind::Media));
        let t0 = Instant::now();
        assert!(a.may_look(t0));
        assert!(!b.may_look(t0));
        assert!(!c.may_look(t0));
        assert!(a.may_look(ms(t0, 10)) && !b.may_look(ms(t0, 10)) && !c.may_look(ms(t0, 10)));
        a.done();
        // The first made goes next.
        assert!(!c.may_look(ms(t0, 20)));
        assert!(b.may_look(ms(t0, 20)));
        b.done();
        assert!(c.may_look(ms(t0, 30)));
    }

    #[test]
    fn live_first_then_control_then_spare() {
        let g = Arc::new(LanTurnstile::default());
        let first = g.join(TurnKind::Media);
        let t0 = Instant::now();
        assert!(first.may_look(t0));
        // Waiting behind it, in the order they arrived: spare, control, live.
        let (spare, ctl, live) = (g.join(TurnKind::Spare), g.join(TurnKind::Control), g.join(TurnKind::Media));
        for t in [10, 30, 50] { assert!(!spare.may_look(ms(t0, t)) && !ctl.may_look(ms(t0, t)) && !live.may_look(ms(t0, t))); }
        first.done();
        assert!(!spare.may_look(ms(t0, 60)) && !ctl.may_look(ms(t0, 60)));
        assert!(live.may_look(ms(t0, 60)));
        live.done();
        assert!(!spare.may_look(ms(t0, 70)));
        assert!(ctl.may_look(ms(t0, 70)));
        ctl.done();
        assert!(spare.may_look(ms(t0, 80)));
    }

    #[test]
    fn live_started_alongside_control_goes_first() {
        let g = Arc::new(LanTurnstile::default());
        let (ctl, live) = (g.join(TurnKind::Control), g.join(TurnKind::Media));
        let t0 = Instant::now();
        // The control session asks a moment sooner, but waits out the grace for a live view.
        assert!(!ctl.may_look(t0));
        assert!(live.may_look(ms(t0, 1)));
        assert!(!ctl.may_look(ms(t0, 30)));
        live.done();
        assert!(ctl.may_look(ms(t0, 40)));
        // Alone, it waits only the grace.
        let g = Arc::new(LanTurnstile::default());
        let ctl = g.join(TurnKind::Control);
        assert!(!ctl.may_look(t0) && !ctl.may_look(ms(t0, 10)));
        assert!(ctl.may_look(ms(t0, 20)));
    }

    #[test]
    fn a_turn_is_held_at_most_max_hold() {
        let g = Arc::new(LanTurnstile::default());
        let (a, b) = (g.join(TurnKind::Media), g.join(TurnKind::Media));
        let t0 = Instant::now();
        assert!(a.may_look(t0));
        let hold = MAX_HOLD.as_millis() as u64;
        let mut t = 10;
        while t < hold { assert!(a.may_look(ms(t0, t)) && !b.may_look(ms(t0, t))); t += 10; }
        assert!(!a.may_look(ms(t0, hold)));
        assert!(b.may_look(ms(t0, hold + 5)));
        // The first waits behind it now, and gets the turn back once it's done.
        assert!(!a.may_look(ms(t0, hold + 10)));
        b.done();
        assert!(a.may_look(ms(t0, hold + 20)));
        // Alone, it keeps it.
        assert!(a.may_look(ms(t0, 3 * hold)));
    }

    #[test]
    fn a_session_that_stops_asking_loses_its_turn_and_place() {
        let g = Arc::new(LanTurnstile::default());
        let (a, b, c) = (g.join(TurnKind::Media), g.join(TurnKind::Media), g.join(TurnKind::Media));
        let t0 = Instant::now();
        assert!(a.may_look(t0));
        assert!(!b.may_look(ms(t0, 1)));
        assert!(!c.may_look(ms(t0, 2)));
        // a and b go quiet (connected without saying so, or gone): c doesn't wait out MAX_HOLD.
        assert!(!c.may_look(ms(t0, 200)));
        assert!(c.may_look(ms(t0, 300)));
    }

    #[test]
    fn leaving_frees_the_turn_and_the_port() {
        let g = Arc::new(LanTurnstile::default());
        let (a, b) = (g.join(TurnKind::Control), g.join(TurnKind::Media));
        let t0 = Instant::now();
        assert!(b.may_look(t0));
        assert!(!a.may_look(ms(t0, 30)));
        assert!(!a.may_look(ms(t0, 50)));
        b.leave();
        assert!(a.may_look(ms(t0, 60)));
        let port: SocketAddr = "192.168.1.2:20000".parse().unwrap();
        assert!(a.claim(port));
        assert!(a.claim(port), "a session may name its own port again");
        let c = g.join(TurnKind::Media);
        assert!(!c.claim(port), "a port another session has");
        assert!(c.claim("192.168.1.2:20001".parse().unwrap()));
        a.leave();
        assert!(b.claim(port));
    }
}
