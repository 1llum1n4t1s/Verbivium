//! Worker・取込バッチ・ブラウザー内の解析で共有する、語の定義と検査。
//! ここは通信にもファイルにも触れない。

pub mod auth;
pub mod formats;
#[cfg(feature = "release")]
pub mod release;
pub mod review;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// 正本の上限。IME ごとの制限は書き出すときに検査する。
pub const MAX_READING: usize = 100;
pub const MAX_SURFACE: usize = 200;
pub const MAX_TAG: usize = 32;
pub const MAX_TAGS_PER_WORD: usize = 10;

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

/// 半角カナ（U+FF66〜U+FF9D）に対応する全角カナ。
const WIDE_KANA: &str = "ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";

/// 濁点（`voiced`）か半濁点の付いた字が、元の字から何番目にあるか。付かない字は 0。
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

/// 半角カナと半角の中黒を全角にする。濁点と半濁点は前のかなと合わせる。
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

/// カタカナをひらがなにする。長音、中黒、ほかの字はそのまま。
pub fn to_hiragana(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// ひらがなをカタカナにする。
fn to_katakana(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{3041}'..='\u{3096}' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// タグの検索語を、名前と slug に当てる形にする。全角半角と大文字小文字をそろえ、
/// かなはひらがな版とカタカナ版も返す。先頭の # は外す。検索語が残らなければ空。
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

/// 語の検索語を、読みに当てる形と、表記に当てる形（入力のままと NFKC）にする。
pub fn word_search_forms(query: &str) -> [String; 3] {
    let query = query.trim();
    [
        to_hiragana(&widen_kana(query)),
        query.nfc().collect(),
        query.nfkc().collect(),
    ]
}

/// 読みをひらがな・長音・中黒にそろえる。ほかの文字があれば理由を返す。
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

/// 制御文字と、見た目を偽れる書字方向の指定・幅の無い空白。
fn is_hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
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

/// タグの名前はそのまま URL の一部（slug）になる。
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

/// メールアドレス、電話番号、郵便番号らしい文字があるか。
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
        || narrow
            .split(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '(' | ')')))
            .any(|run| {
                let digits = run.chars().filter(char::is_ascii_digit).count();
                let postal = digits == 7 && run.len() == 8 && run.as_bytes().get(3) == Some(&b'-');
                postal
                    || ((10..=11).contains(&digits) && run.trim_start_matches('(').starts_with('0'))
            })
}

impl Word {
    /// 投稿や取込の 1 語を整える。使えなければ理由を返す。
    pub fn normalized(reading: &str, surface: &str, pos: Pos) -> Result<Word, &'static str> {
        Ok(Word {
            reading: normalize_reading(reading)?,
            surface: normalize_surface(surface)?,
            pos,
        })
    }
}
