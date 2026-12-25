//! exness_feed.go: the EXNESS: markets of the Exness trading account. Owner:
//! feeds and caches.
//!
//! The lead's code calls `exness_feed` and `load_exness`.

use rb_market as market;

use crate::model::Model;

impl Model {
    // HOOK(feeds): port exnessFeed (exness_feed.go): the client of the Exness
    // trading account; with no account its every call says how to set one up.
    pub fn exness_feed(&self) -> market::Exness {
        market::Exness::default()
    }

    // HOOK(feeds): port loadExness (exness_feed.go).
    pub fn load_exness(&mut self) {}
}
