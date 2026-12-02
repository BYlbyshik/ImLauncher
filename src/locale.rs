//! Language selection for messages produced outside the Slint event loop.
use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_english(value: bool) {
    ENGLISH.store(value, Ordering::Relaxed);
}

pub(crate) fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub(crate) fn text(russian: &'static str, english_text: &'static str) -> &'static str {
    if english() { english_text } else { russian }
}

// Each format string is checked by Rust, including its named parameters.
macro_rules! message {
    ($ru:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if crate::locale::english() {
            format!($en $(, $arg)*)
        } else {
            format!($ru $(, $arg)*)
        }
    };
}
pub(crate) use message;
