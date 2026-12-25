//! OpenBar's words in the language shown. The code writes them in Chinese, as
//! OpenBar first spoke; [`t`] and [`tf!`] give the English where it is shown.
//!
//! ```
//! # use rb_lang::{t, tf};
//! let _scope = rb_lang::scoped("en");
//! assert_eq!(t("取消"), "Cancel");
//! let n = 3usize;
//! assert_eq!(tf!("%d 根", n), rb_lang::sprintf!(rb_lang::t("%d 根"), 3));
//! ```
//!
//! [`tf!`] formats with Go's verbs (see [`go`]). It takes numbers, bools,
//! strings, lists of those, and anything else that is `Display`. An
//! `anyhow::Error` shows only its outermost message that way: pass
//! `format!("{err:#}")` for Go's "outer: inner" chain.

mod en;
mod en_app;
mod en_edgar;
pub mod go;

use std::cell::Cell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

thread_local! {
    static SCOPED: Cell<Option<bool>> = const { Cell::new(None) };
}

// A later entry replaces an earlier one, as the Go files' init functions do.
static TABLE: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| en_app::EN.iter().chain(en_edgar::EN).chain(en::EN).copied().collect());

fn is_english_tag(tag: &str) -> bool {
    !tag.is_empty() && !tag.starts_with("zh")
}

/// Shows the language of `tag`, a locale name: Chinese for any Chinese
/// ("zh-Hans", "zh-Hant") and for an empty tag, English for the rest. The
/// language is process-wide; tests use [`scoped`] instead.
pub fn set(tag: &str) {
    ENGLISH.store(is_english_tag(tag), Ordering::Relaxed);
}

/// Whether OpenBar shows English.
pub fn is_english() -> bool {
    SCOPED
        .get()
        .unwrap_or_else(|| ENGLISH.load(Ordering::Relaxed))
}

/// Overrides the language on this thread until the guard drops, so tests
/// running in parallel do not disturb each other. Work moved to other threads
/// does not see it (`#[tokio::test]`'s default single-thread runtime does).
#[must_use = "the override ends when the guard is dropped"]
pub fn scoped(tag: &str) -> Scoped {
    Scoped {
        previous: SCOPED.replace(Some(is_english_tag(tag))),
        _thread: PhantomData,
    }
}

/// Restores the previous language of the thread when dropped.
pub struct Scoped {
    previous: Option<bool>,
    _thread: PhantomData<*const ()>,
}

impl Drop for Scoped {
    fn drop(&mut self) {
        SCOPED.set(self.previous);
    }
}

/// The English of the Chinese text `s`, whatever language is shown.
pub fn english(s: &str) -> Option<&'static str> {
    TABLE.get(s).copied()
}

/// Every (Chinese, English) pair, in the order the Go files declare them.
pub fn entries() -> &'static [(&'static str, &'static str)] {
    en::EN
}

/// `s`, written in Chinese, in the language shown: `s` itself where there is
/// no English for it, as for a stock's own Chinese name. A word that says two
/// things in English carries which after a bar, "坐标|画线": the bar and what
/// follows it never show.
pub fn t(s: &str) -> String {
    if is_english()
        && let Some(e) = english(s)
    {
        return e.to_owned();
    }
    s.split_once('|').map_or(s, |(head, _)| head).to_owned()
}

/// `fmt.Sprintf` of `format`, written in Chinese, in the language shown.
/// Takes the format and any number of arguments: `tf!("%d分", n)`.
#[macro_export]
macro_rules! tf {
    ($format:expr $(, $arg:expr)* $(,)?) => {
        $crate::go::sprintf(&$crate::t(::core::convert::AsRef::<str>::as_ref(&$format)), &[$($crate::arg!($arg)),*])
    };
}

/// Go's `fmt.Sprintf`, without translation: `sprintf!("%.2f%%", pct)`.
#[macro_export]
macro_rules! sprintf {
    ($format:expr $(, $arg:expr)* $(,)?) => {
        $crate::go::sprintf(::core::convert::AsRef::<str>::as_ref(&$format), &[$($crate::arg!($arg)),*])
    };
}

/// Turns any argument of [`tf!`] into a [`go::Value`].
#[macro_export]
macro_rules! arg {
    ($arg:expr) => {{
        #[allow(unused_imports)]
        use $crate::go::{ViaDisplay as _, ViaValue as _};
        #[allow(clippy::needless_borrow)]
        let value = (&&$crate::go::Wrap(&$arg)).go_value();
        value
    }};
}
