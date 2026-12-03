//! Locale used by player-facing messages produced in Rust, including worker threads.
use std::fmt::{Display, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::LazyLock;
use std::collections::HashMap;

const LANGUAGES: [&str; 7] = ["ru", "en", "be", "uk", "fr", "de", "it"];
static CURRENT: AtomicU8 = AtomicU8::new(0);

pub(crate) fn set_language(code: &str) {
    let index = LANGUAGES.iter().position(|&language| language == code).unwrap_or(0);
    CURRENT.store(index as u8, Ordering::Relaxed);
}

// Only the selected dictionaries are decoded. Cargo embeds the UTF-8 data in the executable.
type Dictionary = HashMap<String, String>;
macro_rules! dictionary {
    ($name:ident, $file:literal) => {
        static $name: LazyLock<Dictionary> = LazyLock::new(|| {
            serde_json::from_str(include_str!($file)).expect("invalid bundled launcher language")
        });
    };
}
dictionary!(ENGLISH, "lang/source.json");
dictionary!(BELARUSIAN, "lang/be.json");
dictionary!(UKRAINIAN, "lang/uk.json");
dictionary!(FRENCH, "lang/fr.json");
dictionary!(GERMAN, "lang/de.json");
dictionary!(ITALIAN, "lang/it.json");

pub(crate) fn text(russian: &'static str, english: &'static str) -> &'static str {
    let dictionary = match CURRENT.load(Ordering::Relaxed) {
        0 => return russian,
        2 => &BELARUSIAN,
        3 => &UKRAINIAN,
        4 => &FRENCH,
        5 => &GERMAN,
        6 => &ITALIAN,
        _ => return english,
    };
    dictionary.get(english).map(String::as_str).unwrap_or(english)
}

pub(crate) fn tr(russian: &'static str) -> &'static str {
    if CURRENT.load(Ordering::Relaxed) == 0 { return russian; }
    let english = ENGLISH.get(russian).map(String::as_str).unwrap_or(russian);
    text(russian, english)
}

/// Translate stock catalog labels while preserving names written by players.
pub(crate) fn display(value: &str) -> String {
    if let Some((russian, english)) = ENGLISH.get_key_value(value) {
        text(russian, english).to_owned()
    } else {
        value.to_owned()
    }
}

/// Recover the stock message template for legacy progress/error classifiers.
/// File names and user values are not interpreted as translated source text.
pub(crate) fn classification_text(message: &str) -> String {
    if CURRENT.load(Ordering::Relaxed) == 0 { return message.to_owned(); }
    let mut matched = None;
    for (russian, english) in ENGLISH.iter() {
        let translated = text(russian, english);
        if translated == message { return russian.clone(); }
        let mut parts = Vec::new();
        let mut rest = translated;
        while let Some((prefix, tail)) = rest.split_once('{') {
            let Some((_, suffix)) = tail.split_once('}') else { break };
            parts.push(prefix);
            rest = suffix;
        }
        if parts.is_empty() || parts[0].trim().len() < 3 { continue; }
        parts.push(rest);
        let Some(mut remaining) = message.strip_prefix(parts[0]) else { continue };
        let mut valid = true;
        for middle in &parts[1..parts.len() - 1] {
            if middle.is_empty() { continue; }
            if let Some((_, tail)) = remaining.split_once(middle) {
                remaining = tail;
            } else {
                valid = false;
                break;
            }
        }
        let length = parts.iter().map(|part| part.len()).sum::<usize>();
        if valid && remaining.ends_with(parts[parts.len() - 1])
            && matched.is_none_or(|(best, _)| length > best)
        {
            matched = Some((length, russian));
        }
    }
    matched.map(|(_, source)| source.clone()).unwrap_or_else(|| message.to_owned())
}

pub(crate) fn formatted(russian: &'static str, values: &[String], named: &[(&str, String)]) -> String {
    let values = values.iter().map(|value| value as &dyn Display).collect::<Vec<_>>();
    let named = named.iter().map(|(key, value)| (*key, value as &dyn Display)).collect::<Vec<_>>();
    render(tr(russian), &values, &named)
}

pub(crate) fn render(template: &str, values: &[&dyn Display], named: &[(&str, &dyn Display)]) -> String {
    let mut result = String::with_capacity(template.len());
    let mut rest = template;
    let mut positional = values.iter().copied();
    while let Some((prefix, tail)) = rest.split_once('{') {
        result.push_str(prefix);
        let Some((key, suffix)) = tail.split_once('}') else {
            result.push('{');
            rest = tail;
            break;
        };
        let name = key.split(':').next().unwrap_or(key);
        let value = if name.is_empty() {
            positional.next()
        } else if let Ok(index) = name.parse::<usize>() {
            values.get(index).copied()
        } else {
            named.iter().find(|(key, _)| *key == name).map(|(_, value)| *value)
        };
        if let Some(value) = value {
            write!(&mut result, "{value}").expect("writing to a String");
        } else {
            result.push('{');
            result.push_str(key);
            result.push('}');
        }
        rest = suffix;
    }
    result.push_str(rest);
    result
}

macro_rules! message {
    ($ru:literal, $en:literal $(, $value:expr)* $(,)? $(; $($key:ident),+)?) => {{
        if false {
            let _ = format!($en $(, $value)* $(, $($key = $key),+)?);
            let _ = format!($ru $(, $value)* $(, $($key = $key),+)?);
        }
        crate::locale::render(
            crate::locale::text($ru, $en),
            &[$(&$value as &dyn ::std::fmt::Display),*],
            &[$($( (stringify!($key), &$key as &dyn ::std::fmt::Display) ),+)?],
        )
    }};
}
pub(crate) use message;

#[cfg(test)]
mod tests {
    use super::*;
    static LANGUAGE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
    #[test]
    fn placeholders_preserve_names_and_user_values() {
        let _guard = LANGUAGE_TEST.lock().unwrap();
        let count = 12;
        let name = "Player {name}";
        assert_eq!(
            render("{name}: {count} / {}", &[&"1.2.3"], &[("name", &name), ("count", &count)]),
            "Player {name}: 12 / 1.2.3",
        );
        assert_eq!(render("{} / {err}", &[&"done"], &[("err", &"network: {detail}")]), "done / network: {detail}");
    }

    #[test]
    fn preformatted_numbers_and_debug_values_keep_their_format() {
        let _guard = LANGUAGE_TEST.lock().unwrap();
        assert_eq!(formatted("Код завершения: {:?}. Можно запустить Crash Doctor.", &[format!("{:?}", Some(1))], &[]),
            render(tr("Код завершения: {:?}. Можно запустить Crash Doctor."), &[&"Some(1)"], &[]));
        assert_eq!(render("{:.1} ГБ", &[&"1.5"], &[]), "1.5 ГБ");
    }
    #[test]
    fn translated_progress_and_network_titles_keep_their_classification() {
        let _guard = LANGUAGE_TEST.lock().unwrap();
        for code in LANGUAGES {
            set_language(code);
            let line = formatted("Проверяем Minecraft {}…", &["1.21.8".into()], &[]);
            assert!(classification_text(&line).to_lowercase().contains("проверяем minecraft"), "{code}: {line} => {}", classification_text(&line));
            assert!(classification_text(tr("Сетевая ошибка runtime/loader")).to_lowercase().contains("сетев"), "{code}");
        }
        set_language("ru");
    }

}
