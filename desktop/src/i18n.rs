//! Translations: `tr("English text")` gives it in the system's language, from `i18n/<language>.json` (English text ->
//! translation). `trf` fills in `{}` placeholders, in order; a translation can reorder them as `{1}`, `{2}`.
//! `python3 desktop/i18n/sync.py` fills them from the phone apps' translations; the rest are written by hand.
use std::collections::HashMap;
use std::sync::OnceLock;

/// The languages the phone apps ship, minus Arabic: egui 0.38 joins Arabic letters but doesn't reorder right-to-left
/// text, so wrapped lines and names or numbers in a sentence come out in the wrong order (emilk/egui#8577 fixes it).
const LANGUAGES: &[(&str, &str)] = &[
    ("de", include_str!("../i18n/de.json")),
    ("en-GB", include_str!("../i18n/en-GB.json")),
    ("es", include_str!("../i18n/es.json")),
    ("es-419", include_str!("../i18n/es-419.json")),
    ("fr", include_str!("../i18n/fr.json")),
    ("hi", include_str!("../i18n/hi.json")),
    ("id", include_str!("../i18n/id.json")),
    ("it", include_str!("../i18n/it.json")),
    ("ja", include_str!("../i18n/ja.json")),
    ("ko", include_str!("../i18n/ko.json")),
    ("nl", include_str!("../i18n/nl.json")),
    ("pl", include_str!("../i18n/pl.json")),
    ("pt-BR", include_str!("../i18n/pt-BR.json")),
    ("pt-PT", include_str!("../i18n/pt-PT.json")),
    ("ru", include_str!("../i18n/ru.json")),
    ("sv", include_str!("../i18n/sv.json")),
    ("th", include_str!("../i18n/th.json")),
    ("tr", include_str!("../i18n/tr.json")),
    ("uk", include_str!("../i18n/uk.json")),
    ("vi", include_str!("../i18n/vi.json")),
    ("zh-Hans", include_str!("../i18n/zh-Hans.json")),
    ("zh-Hant", include_str!("../i18n/zh-Hant.json")),
];

/// A system locale (`ru-RU`, `zh-Hant-TW`, `pt_BR`, `en-US`, `C`) -> one of LANGUAGES, "" for English, None if not shipped.
fn language(locale: &str) -> Option<&'static str> {
    let parts: Vec<String> = locale.split(['-', '_', '.', '@']).map(str::to_lowercase).collect();
    let has = |p: &str| parts[1..].iter().any(|x| x == p);
    let lang = match parts[0].as_str() {
        "en" | "c" | "posix" => if ["gb", "ie", "au", "nz"].iter().any(|r| has(r)) { "en-GB" } else { "" },
        "zh" => if ["hant", "tw", "hk", "mo"].iter().any(|r| has(r)) { "zh-Hant" } else { "zh-Hans" },
        "es" => if parts.len() == 1 || has("es") { "es" } else { "es-419" },
        "pt" => if has("pt") { "pt-PT" } else { "pt-BR" },
        "in" => "id",
        l => return LANGUAGES.iter().find(|x| x.0 == l).map(|x| x.0),
    };
    Some(lang)
}

fn table() -> &'static HashMap<String, String> {
    static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
    TABLE.get_or_init(|| {
        if cfg!(test) { return HashMap::new(); }
        // MESHPLUS_LANG=ru overrides the system's language
        let lang = std::env::var("MESHPLUS_LANG").into_iter().chain(sys_locale::get_locales()).find_map(|l| language(&l)).unwrap_or("");
        LANGUAGES.iter().find(|x| x.0 == lang).and_then(|x| serde_json::from_str(x.1).ok()).unwrap_or_default()
    })
}

pub fn tr(english: &'static str) -> &'static str {
    table().get(english).map_or(english, String::as_str)
}

pub fn trf(english: &'static str, args: &[&str]) -> String {
    fill(tr(english), args)
}

fn fill(template: &str, args: &[&str]) -> String {
    let (mut out, mut rest, mut next) = (String::new(), template, 0);
    while let Some((before, after)) = rest.split_once('{') {
        let Some((n, after)) = after.split_once('}') else { break };
        out.push_str(before);
        let i = if n.is_empty() { next += 1; next - 1 } else { n.parse::<usize>().map_or(usize::MAX, |n| n.wrapping_sub(1)) };
        out.push_str(args.get(i).copied().unwrap_or(""));
        rest = after;
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales() {
        assert_eq!(language("ru_RU.UTF-8"), Some("ru"));
        assert_eq!(language("en-US"), Some(""));
        assert_eq!(language("en_GB.UTF-8"), Some("en-GB"));
        assert_eq!(language("zh-Hant-TW"), Some("zh-Hant"));
        assert_eq!(language("zh_CN"), Some("zh-Hans"));
        assert_eq!(language("es-MX"), Some("es-419"));
        assert_eq!(language("es_ES"), Some("es"));
        assert_eq!(language("pt_PT"), Some("pt-PT"));
        assert_eq!(language("pt-BR"), Some("pt-BR"));
        assert_eq!(language("C"), Some("")); // LC_ALL=C means English, whatever LANG says
        assert_eq!(language("ar-EG"), None);
    }

    #[test]
    fn placeholders() {
        assert_eq!(fill("Connecting to {}…", &["Base"]), "Connecting to Base…");
        assert_eq!(fill("{2} над {1}", &["a", "b"]), "b над a");
        assert_eq!(fill("{} {}", &["{}", "x"]), "{} x"); // a name with braces stays as it is
    }

    /// Every `tr`/`trf` text in the code is in every language, with the same placeholders.
    #[test]
    fn complete() {
        let mut texts = vec![];
        for file in ["main.rs", "mesh.rs", "links.rs", "settings.rs", "map.rs", "mqtt.rs"] {
            let src = std::fs::read_to_string(format!("{}/src/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
            for call in ["tr(\"", "trf(\""] {
                for (i, _) in src.match_indices(call).filter(|(i, _)| !src[..*i].ends_with(|c: char| c.is_alphanumeric() || c == '_')) {
                    // up to the closing quote, unescaped as the compiler does
                    let (mut text, mut chars) = (String::new(), src[i + call.len()..].chars());
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => text.push(match chars.next() { Some('n') => '\n', Some(c) => c, None => break }),
                            c => text.push(c),
                        }
                    }
                    texts.push(text);
                }
            }
        }
        // texts that reach tr() through a variable
        texts.extend(crate::mesh::REGIONS.iter().map(|r| r.1.to_string()));
        texts.extend([crate::links::OUT_OF_REACH, "Not set", "USB", "Wi-Fi", "Bluetooth"].map(String::from));
        let holes = |s: &str| { let mut v: Vec<char> = fill(s, &["\u{1}", "\u{2}", "\u{3}"]).chars().filter(|c| *c < ' ').collect(); v.sort(); v };
        for (lang, json) in LANGUAGES {
            let t: HashMap<String, String> = serde_json::from_str(json).unwrap_or_else(|e| panic!("{lang}: {e}"));
            for text in &texts {
                if *lang == "en-GB" { continue; } // only where British spelling differs
                let Some(x) = t.get(text) else { panic!("{lang} has no translation for {text:?}") };
                assert_eq!(holes(x), holes(text), "{lang}: placeholders of {text:?}");
            }
            if let Some(f) = t.get("%b %-d, %H:%M") { // a bad date format would panic when shown
                use std::fmt::Write;
                assert!(write!(String::new(), "{}", chrono::Local::now().format(f)).is_ok(), "{lang}: date format {f:?}");
            }
        }
    }
}
