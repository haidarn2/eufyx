//! Favourites and deleting events, wherever an event row is shown (the Events tab, the player's list): a row asks
//! through [`request`], and [`EventEdits::show`] (drawn by the app every frame) runs it. A favourite is set at once
//! (the star changes straight away and goes back if the HomeBase says no); a delete asks first. Only 24/7-free event
//! recordings are ever deleted (the core refuses anything else).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::{Color32, Id, Pos2, Ui};
use eufy_core::{DeleteOutcome, RecordedEvent};

use crate::dialog::{self, Answer};
use crate::model::Model;
use crate::rt::{self, Tx};
use crate::theme::*;

/// Favourites are hidden for now: the HomeBase doesn't take eufy's favourite command from here (it answers with zeros
/// and stalls its event list for a minute; CLAUDE.md). Set true again once that works.
pub const FAVOURITES: bool = false;

#[derive(Clone)]
pub enum Request {
    Favorite(RecordedEvent, bool),
    Delete(Vec<RecordedEvent>),
}

fn queue_id() -> Id { Id::unique("event-edit-requests") }

/// Ask for a change (from inside a row: it runs on the app's next pass).
pub fn request(ctx: &egui::Context, r: Request) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<Request>>(queue_id()).push(r));
    ctx.request_repaint();
}

enum Done {
    Favorite { sn: String, id: String, wanted: bool, res: Result<bool, String> },
    Delete { res: Vec<(String, Result<DeleteOutcome, String>)>, asked: usize },
}

/// An edit as it now stands in the lists (the Events tab's are changed here; a player's own list takes these).
pub enum Change {
    Favorite { sn: String, id: String, on: bool },
    Removed { sn: String, ids: Vec<String> },
}

pub struct EventEdits {
    tx: Tx<Done>,
    rx: std::sync::mpsc::Receiver<Done>,
    confirm: Option<Vec<RecordedEvent>>,
    deleting: bool,
    in_flight: HashMap<String, bool>,
    note: Option<(String, Color32, Instant)>,
    /// Bumped when a delete removed events (the Events tab clears its selection).
    pub deleted_gen: u64,
    /// The edits made since the app last took them (see [`Change`]).
    pub changes: Vec<Change>,
}

fn key(e: &RecordedEvent) -> String { format!("{}{}", e.sn, e.id) }

impl EventEdits {
    pub fn new(ctx: &egui::Context) -> EventEdits {
        let (tx, rx) = rt::channel(ctx);
        EventEdits { tx, rx, confirm: None, deleting: false, in_flight: HashMap::new(), note: None, deleted_gen: 0, changes: Vec::new() }
    }

    pub fn dialog_open(&self) -> bool { self.confirm.is_some() }
    pub fn deleting(&self) -> bool { self.deleting }

    fn set_favorite_in_model(&mut self, m: &mut Model, sn: &str, id: &str, on: bool) {
        self.changes.push(Change::Favorite { sn: sn.to_string(), id: id.to_string(), on });
        m.events_version += 1;
        for d in m.events.days.iter_mut() {
            if let Some(list) = d.events.as_mut() {
                for e in list.iter_mut().filter(|e| e.sn == sn && e.id == id) {
                    e.favorite = on;
                }
            }
        }
    }

    pub fn show(&mut self, ui: &Ui, m: &mut Model) {
        let asked: Vec<Request> = ui.ctx().data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<Request>>(queue_id())));
        for r in asked {
            match r {
                Request::Favorite(e, on) => self.favorite(m, e, on),
                Request::Delete(list) => {
                    let list: Vec<RecordedEvent> = list.into_iter().take(50).collect();
                    if !list.is_empty() && !self.deleting {
                        self.confirm = Some(list);
                    }
                }
            }
        }
        while let Ok(d) = self.rx.try_recv() {
            match d {
                Done::Favorite { sn, id, wanted, res } => {
                    self.in_flight.remove(&format!("{sn}{id}"));
                    match res {
                        Ok(now) => {
                            self.set_favorite_in_model(m, &sn, &id, now);
                            if now != wanted {
                                self.note = Some(("The HomeBase didn't keep the change".into(), WARN, Instant::now()));
                            }
                        }
                        Err(e) => {
                            self.set_favorite_in_model(m, &sn, &id, !wanted);
                            m.log(&format!("[app] favourite failed: {e}"));
                            self.note = Some((format!("Couldn't change the favourite: {e}"), BAD, Instant::now()));
                        }
                    }
                }
                Done::Delete { res, asked } => {
                    self.deleting = false;
                    let mut removed = 0;
                    let mut errors = Vec::new();
                    for (sn, r) in res {
                        match r {
                            Ok(o) => {
                                removed += o.removed.len();
                                self.changes.push(Change::Removed { sn: sn.clone(), ids: o.removed.to_vec() });
                                m.events_version += 1;
                                for d in m.events.days.iter_mut() {
                                    if let Some(list) = d.events.as_mut() {
                                        list.retain(|e| !(e.sn == sn && o.removed.contains(&e.id)));
                                    }
                                }
                            }
                            Err(e) => errors.push(e),
                        }
                    }
                    self.deleted_gen += 1;
                    let (s, c) = if let Some(e) = errors.first() {
                        (format!("Couldn't delete: {e}"), BAD)
                    } else if removed == asked {
                        (if asked == 1 { "Event deleted".to_string() } else { format!("{asked} events deleted") }, OK)
                    } else {
                        (format!("{removed} of {asked} deleted; the HomeBase still lists the rest"), WARN)
                    };
                    m.log(&format!("[app] delete: {removed} of {asked} removed"));
                    self.note = Some((s, c, Instant::now()));
                }
            }
        }
        // The delete confirm.
        if let Some(list) = self.confirm.clone() {
            let n = list.len();
            let title = if n == 1 { "Delete this event?".to_string() } else { format!("Delete {n} events?") };
            let body = "The recording and its picture are removed from the HomeBase. This can't be undone.";
            match dialog::confirm(ui, Id::unique("event-delete-confirm"), &title, body, "Delete", true, false) {
                Answer::Open => {}
                Answer::Cancel => self.confirm = None,
                Answer::Confirm => {
                    self.confirm = None;
                    self.delete(m, list);
                }
            }
        }
        if let Some((s, c, at)) = &self.note {
            if at.elapsed() > Duration::from_secs(5) {
                self.note = None;
            } else {
                let r = ui.ctx().content_rect();
                dialog::toast(ui, Pos2::new(r.center().x, r.bottom() - 110.0), s, *c, r.width() - 32.0);
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
        }
        if self.deleting {
            let r = ui.ctx().content_rect();
            dialog::toast(ui, Pos2::new(r.center().x, r.bottom() - 110.0), "Deleting…", TEXT, r.width() - 32.0);
        }
    }

    fn favorite(&mut self, m: &mut Model, e: RecordedEvent, on: bool) {
        let k = key(&e);
        if self.in_flight.contains_key(&k) {
            return;
        }
        self.in_flight.insert(k, on);
        self.set_favorite_in_model(m, &e.sn, &e.id, on);
        let (b, tx) = (m.backend.clone(), self.tx.clone());
        rt::spawn(async move {
            let res = b.set_favorite(&e.sn, &e.id, on).await.map_err(|x| x.to_string());
            tx.send(Done::Favorite { sn: e.sn, id: e.id, wanted: on, res });
        });
    }

    fn delete(&mut self, m: &mut Model, list: Vec<RecordedEvent>) {
        self.deleting = true;
        let asked = list.len();
        let mut by: Vec<(String, Vec<String>)> = Vec::new();
        for e in list {
            match by.iter_mut().find(|(s, _)| *s == e.sn) {
                Some((_, ids)) => ids.push(e.id),
                None => by.push((e.sn, vec![e.id])),
            }
        }
        let (b, tx) = (m.backend.clone(), self.tx.clone());
        rt::spawn(async move {
            let mut res = Vec::new();
            for (sn, ids) in by {
                let r = b.delete_events(&sn, &ids).await.map_err(|x| x.to_string());
                res.push((sn, r));
            }
            tx.send(Done::Delete { res, asked });
        });
    }
}
