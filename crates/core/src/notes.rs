//! notes.go: per-symbol chart notes, the trade journal. Owner: settings.
//!
//! Ported by the lead: `ChartNote`, `max_note_id`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::Model;

fn zero_f(v: &f64) -> bool {
    *v == 0.0
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChartNote {
    pub id: i64,
    pub text: String,
    #[serde(skip_serializing_if = "zero_f")]
    pub price: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub interval: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub author: String,
    pub created_at: i64,
}

impl ChartNote {
    pub fn valid(&self) -> bool {
        !self.text.trim().is_empty()
    }
}

pub fn max_note_id(all: &BTreeMap<String, Vec<ChartNote>>) -> i64 {
    all.values().flatten().map(|n| n.id).max().unwrap_or(0).max(0)
}

/// A note and its market, for the list of every market's.
#[derive(Debug, Clone, Default)]
pub struct NoteEntry {
    pub sym: String,
    pub note: ChartNote,
}

#[derive(Default)]
pub struct NotesState {
    pub open: bool,
    pub input: String,
    pub focus: bool,
    /// The last note's ID.
    pub id: i64,
}

impl Model {
    pub fn open_notes(&mut self) {
        self.notes.open = true;
        self.notes.focus = true;
        self.publish_ui();
    }

    /// Keeps a note for `sym` ("" the active chart's), stamped with the price
    /// and bar size when known.
    pub fn add_note(&mut self, sym: &str, text: &str, author: &str) -> Option<ChartNote> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let sym = match sym.trim() {
            "" => self.active_cell().symbol.clone(),
            s => s.to_owned(),
        };
        let cell = self.cells().iter().find(|c| c.symbol == sym);
        let interval = cell.map_or(String::new(), |c| c.interval.clone());
        let mut price = cell.and_then(|c| c.bars.last()).map_or(0.0, |b| b.c);
        if price <= 0.0 {
            price = self.quotes.get(&sym).map_or(0.0, |q| q.last.max(0.0));
        }
        self.notes.id = self.notes.id.max(max_note_id(&self.set.notes)) + 1;
        let note = ChartNote { id: self.notes.id, text: text.into(), price, interval, author: author.trim().into(), created_at: self.now() };
        self.set.notes.entry(sym).or_default().push(note.clone());
        self.save();
        self.publish_ui();
        Some(note)
    }

    /// Removes note `id` of `sym` ("" wherever it is).
    pub fn delete_note(&mut self, sym: &str, id: i64) -> bool {
        let found = self.set.notes.iter().find(|(s, ns)| (sym.is_empty() || *s == sym) && ns.iter().any(|n| n.id == id));
        let Some(key) = found.map(|(s, _)| s.clone()) else { return false };
        if let Some(ns) = self.set.notes.get_mut(&key) {
            ns.retain(|n| n.id != id);
            if ns.is_empty() {
                self.set.notes.remove(&key);
            }
        }
        self.save();
        self.publish_ui();
        true
    }

    /// The notes of `sym`, or of every market, the newest first.
    pub fn sorted_notes(&self, all: bool, sym: &str) -> Vec<NoteEntry> {
        let mut out: Vec<NoteEntry> = self
            .set
            .notes
            .iter()
            .filter(|(s, _)| all || *s == sym)
            .flat_map(|(s, ns)| ns.iter().map(|n| NoteEntry { sym: s.clone(), note: n.clone() }))
            .collect();
        out.sort_by(|x, y| (y.note.created_at, y.note.id).cmp(&(x.note.created_at, x.note.id)));
        out
    }
}
