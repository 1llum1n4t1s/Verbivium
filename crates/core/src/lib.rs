pub mod auth;
pub mod category;
pub mod formats;
#[cfg(feature = "release")]
pub mod release;
pub mod report;
pub mod review;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

pub const MAX_READING: usize = 100;
pub const MAX_SURFACE: usize = 200;
pub const MAX_TAG: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pos {
    Noun,
    ProperNoun,
    Person,
    Surname,
    GivenName,
    Place,
    Organization,
    ShortReading,
}

impl Pos {
    pub const ALL: [Pos; 8] = [
        Pos::Noun,
        Pos::ProperNoun,
        Pos::Person,
        Pos::Surname,
        Pos::GivenName,
        Pos::Place,
        Pos::Organization,
        Pos::ShortReading,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Pos::Noun => "noun",
            Pos::ProperNoun => "proper-noun",
            Pos::Person => "person",
            Pos::Surname => "surname",
            Pos::GivenName => "given-name",
            Pos::Place => "place",
            Pos::Organization => "organization",
            Pos::ShortReading => "short-reading",
        }
    }

    pub fn parse(text: &str) -> Option<Pos> {
        Pos::ALL.into_iter().find(|pos| pos.as_str() == text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Word {
    pub reading: String,
    pub surface: String,
    pub pos: Pos,
}

const WIDE_KANA: &str = "ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";

fn mark_step(kana: char, voiced: bool) -> u32 {
    const VOICEABLE: &str =
        "かきくけこさしすせそたちつてとはひふへほカキクケコサシスセソタチツテトハヒフヘホ";
    if !voiced {
        return if "はひふへほハヒフヘホ".contains(kana) {
            2
        } else {
            0
        };
    }
    match kana {
        'う' | 'ウ' => 'ゔ' as u32 - 'う' as u32,
        _ if VOICEABLE.contains(kana) => 1,
        _ => 0,
    }
}

pub fn widen_kana(text: &str) -> String {
    let mut wide = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{FF65}' => wide.push('・'),
            '\u{FF66}'..='\u{FF9D}' => wide.extend(WIDE_KANA.chars().nth(c as usize - 0xFF66)),
            '\u{FF9E}' | '\u{FF9F}' | '\u{3099}'..='\u{309C}' => {
                let previous = wide.pop();
                let voiced = matches!(c, '\u{FF9E}' | '\u{3099}' | '\u{309B}');
                let step = previous.map_or(0, |p| mark_step(p, voiced));
                match previous.and_then(|p| char::from_u32(p as u32 + step)) {
                    Some(composed) if step > 0 => wide.push(composed),
                    _ => {
                        wide.extend(previous);
                        wide.push(c);
                    }
                }
            }
            _ => wide.push(c),
        }
    }
    wide
}

pub fn to_hiragana(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn to_katakana(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{3041}'..='\u{3096}' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

pub fn tag_search_forms(query: &str) -> Vec<String> {
    let folded: String = query.trim().nfkc().flat_map(char::to_lowercase).collect();
    let folded = folded.trim_start_matches('#').trim();
    if folded.is_empty() {
        return Vec::new();
    }
    let mut forms = vec![folded.to_string(), to_hiragana(folded), to_katakana(folded)];
    forms.sort();
    forms.dedup();
    forms
}

pub fn word_search_forms(query: &str) -> [String; 3] {
    let query = query.trim();
    [
        to_hiragana(&widen_kana(query)),
        query.nfc().collect(),
        query.nfkc().collect(),
    ]
}

pub fn normalize_reading(raw: &str) -> Result<String, &'static str> {
    let reading = to_hiragana(&widen_kana(raw.trim()));
    if reading.is_empty() {
        return Err("読みが空です");
    }
    if !reading
        .chars()
        .all(|c| matches!(c, '\u{3041}'..='\u{3096}' | '\u{30FB}' | '\u{30FC}'))
    {
        return Err("読みに使えるのは、ひらがな、長音（ー）、中黒（・）だけです");
    }
    if reading.chars().count() > MAX_READING {
        return Err("読みが長すぎます");
    }
    Ok(reading)
}

fn is_hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}')
}

fn join_dashed_digits(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let digit_at = |index: Option<usize>, bracket: char| {
        index
            .and_then(|i| chars.get(i))
            .is_some_and(|&c| c.is_ascii_digit() || c == bracket)
    };
    chars
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let dash = matches!(c, '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{30FC}');
            if dash && digit_at(i.checked_sub(1), ')') && digit_at(Some(i + 1), '(') {
                '-'
            } else {
                c
            }
        })
        .collect()
}

pub fn normalize_surface(raw: &str) -> Result<String, &'static str> {
    let surface: String = raw.trim().nfc().collect();
    if surface.is_empty() {
        return Err("語句が空です");
    }
    if surface.chars().count() > MAX_SURFACE || surface.chars().any(is_hidden_char) {
        return Err("語句が長すぎるか、使えない文字を含みます");
    }
    Ok(surface)
}

pub fn normalize_tag(raw: &str) -> Result<String, &'static str> {
    let tag: String = raw
        .trim()
        .trim_start_matches(['#', '＃'])
        .nfkc()
        .flat_map(char::to_lowercase)
        .collect();
    let allowed = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | 'ー' | '・');
    if tag.is_empty() || tag.chars().count() > MAX_TAG || !tag.chars().all(allowed) {
        return Err("タグに使えるのは、32 文字までの文字・数字・-・_ です");
    }
    Ok(tag)
}

pub fn looks_private(text: &str) -> bool {
    let narrow: String = text.nfkc().collect();
    let email = narrow.split_whitespace().any(|part| {
        part.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain
                    .split_once('.')
                    .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
        })
    });
    email
        || narrow.contains('〒')
        || join_dashed_digits(&narrow)
            .split(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '(' | ')')))
            .any(|run| {
                let digits = run.chars().filter(char::is_ascii_digit).count();
                let postal = digits == 7 && run.len() == 8 && run.as_bytes().get(3) == Some(&b'-');
                postal
                    || ((10..=11).contains(&digits) && run.trim_start_matches('(').starts_with('0'))
            })
}

impl Word {
    pub fn normalized(reading: &str, surface: &str, pos: Pos) -> Result<Word, &'static str> {
        Ok(Word {
            reading: normalize_reading(reading)?,
            surface: normalize_surface(surface)?,
            pos,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_phone_numbers_written_with_dash_lookalikes() {
        for dash in ('\u{2010}'..='\u{2015}').chain(['\u{2212}', '\u{30FC}', '\u{FF70}']) {
            assert!(
                looks_private(&format!("090{dash}1234{dash}5678")),
                "{dash:?}"
            );
        }
        assert!(looks_private("03(1234)\u{2010}5678"));
        assert!(looks_private("03\u{30FC}(1234)5678"));
        assert!(looks_private("100\u{2212}0001"));
        for text in [
            "スーパー",
            "第2ー3",
            "ー09012345ー",
            "090 1234 5678",
            "090.1234.5678",
        ] {
            assert!(!looks_private(text), "{text}");
        }
    }

    #[test]
    fn rejects_hidden_characters_in_surfaces() {
        for c in ['\u{061C}', '\u{2028}', '\u{2029}', '\u{00AD}', '\u{180E}']
            .into_iter()
            .chain('\u{2060}'..='\u{2064}')
            .chain('\u{206A}'..='\u{206F}')
        {
            assert!(normalize_surface(&format!("あ{c}い")).is_err(), "{c:?}");
        }
        for c in ['\u{200C}', '\u{200D}', '\u{FE0F}', '\u{E0100}', '\u{E0067}'] {
            assert!(normalize_surface(&format!("あ{c}い")).is_ok(), "{c:?}");
        }
    }
}
