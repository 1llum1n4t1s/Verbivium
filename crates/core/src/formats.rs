use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::{Pos, Word, looks_private, widen_kana};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    MicrosoftIme,
    Google,
    Atok,
}

const POS_NAMES: [(Pos, &str, &str, &str); 8] = [
    (Pos::Noun, "名詞", "名詞", "名詞"),
    (Pos::ProperNoun, "固有名詞", "固有名詞", "固有一般"),
    (Pos::Person, "人名", "人名", "固有人他"),
    (Pos::Surname, "姓", "姓", "固有人姓"),
    (Pos::GivenName, "名", "名", "固有人名"),
    (Pos::Place, "地名その他", "地名", "固有地名"),
    (Pos::Organization, "組織", "組織", "固有組織"),
    (Pos::ShortReading, "短縮よみ", "短縮よみ", "短縮読み"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PosMatch {
    Mapped(Pos),
    AsNoun,
    Special,
    Unsupported,
    Unknown,
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let units: Vec<u16> = pairs.iter().map(|pair| unit(*pair)).collect();
    String::from_utf16(&units).ok()
}

pub fn decode(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return std::str::from_utf8(rest).ok().map(str::to_string);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return utf16(rest, u16::from_be_bytes);
    }
    if bytes.contains(&0) {
        return None;
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some(text.to_string());
    }
    encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(|text| text.into_owned())
}

fn normalize_pos(raw: &str) -> String {
    let narrow: String = widen_kana(raw.trim())
        .chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect();
    let name = narrow.split(':').next().unwrap_or_default();
    name.trim_end_matches(['$', '*']).trim().to_string()
}

fn atok_number(number: u32) -> PosMatch {
    match number {
        1 => PosMatch::Mapped(Pos::Noun),
        7 | 8 => PosMatch::Mapped(Pos::ProperNoun),
        4 => PosMatch::Mapped(Pos::Person),
        2 => PosMatch::Mapped(Pos::Surname),
        3 => PosMatch::Mapped(Pos::GivenName),
        5 => PosMatch::Mapped(Pos::Place),
        6 => PosMatch::Mapped(Pos::Organization),
        74 => PosMatch::Mapped(Pos::ShortReading),
        9..=18 | 39..=41 | 70 => PosMatch::AsNoun,
        20 | 22..=38 | 42..=69 => PosMatch::Unsupported,
        _ => PosMatch::Unknown,
    }
}

const AS_NOUN_NAMES: &[&str] = &[
    "",
    "さ変名詞",
    "ざ変名詞",
    "形動名詞",
    "副詞的名詞",
    "さ変形動名詞",
    "名詞サ変",
    "名詞ザ変",
    "名詞形動",
    "名サ形動",
    "形容動詞",
    "形動タリ",
    "代名詞",
    "人称代名詞",
    "指示代名詞",
    "数",
    "数量",
    "数詞",
    "副詞",
    "連体詞",
    "接続詞",
    "感動詞",
    "独立語",
    "慣用句",
    "単漢字",
    "その他自立語",
    "短縮語",
    "解析不能文字",
    "顔文字",
    "顔",
    "記号",
    "英字",
    "アルファベット",
    "句読点",
    "複合語",
];

const UNSUPPORTED_PARTS: &[&str] = &[
    "動詞",
    "五段",
    "四段",
    "一段",
    "変格",
    "形容詞",
    "接頭",
    "接尾",
    "助数詞",
    "冠数詞",
    "終助詞",
];

fn map_pos(raw: &str, numeric: bool) -> PosMatch {
    let name = normalize_pos(raw);
    if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) {
        return match name.parse() {
            Ok(number) if numeric => atok_number(number),
            _ => PosMatch::Unknown,
        };
    }
    match name.as_str() {
        "名詞" | "品詞なし" => PosMatch::Mapped(Pos::Noun),
        "固有名詞" | "物品" | "固有一般" | "固有商品" => {
            PosMatch::Mapped(Pos::ProperNoun)
        }
        "人名" | "固有人他" => PosMatch::Mapped(Pos::Person),
        "姓" | "固有人姓" => PosMatch::Mapped(Pos::Surname),
        "名" | "固有人名" => PosMatch::Mapped(Pos::GivenName),
        "地名その他" | "地名" | "国" | "県" | "郡" | "区" | "市" | "町" | "村" | "駅"
        | "固有地名" => PosMatch::Mapped(Pos::Place),
        "組織" | "社名" | "建築物" | "固有組織" => PosMatch::Mapped(Pos::Organization),
        "短縮よみ" | "短縮読み" => PosMatch::Mapped(Pos::ShortReading),
        "抑制単語" | "サジェストのみ" => PosMatch::Special,
        other if AS_NOUN_NAMES.contains(&other) => PosMatch::AsNoun,
        other if UNSUPPORTED_PARTS.iter().any(|part| other.contains(part)) => PosMatch::Unsupported,
        _ => PosMatch::Unknown,
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Parsed {
    pub words: Vec<Word>,
    pub duplicates: usize,
    pub excluded: BTreeMap<&'static str, usize>,
}

fn parse_line(line: &str, numeric: bool) -> Result<Word, &'static str> {
    if looks_private(line) {
        return Err("メールアドレス・電話番号・郵便番号らしい文字がある");
    }
    let columns: Vec<&str> = line.splitn(4, '\t').collect();
    let &[reading, surface, ..] = columns.as_slice() else {
        return Err("列が足りない");
    };
    let pos = match map_pos(columns.get(2).copied().unwrap_or_default(), numeric) {
        PosMatch::Mapped(pos) => pos,
        PosMatch::AsNoun => Pos::Noun,
        PosMatch::Special => return Err("抑制単語など"),
        PosMatch::Unsupported => return Err("対応していない品詞"),
        PosMatch::Unknown => return Err("品詞を判別できない"),
    };
    Word::normalized(reading, surface, pos)
}

pub fn parse(text: &str) -> Parsed {
    let lines = || text.split(['\r', '\n']);
    let numeric = lines().next().is_some_and(|first| {
        let first = first.to_ascii_lowercase();
        first.starts_with("!!atok_tango_text_header") || first.starts_with("!!dicut")
    });
    let mut parsed = Parsed::default();
    let mut seen = HashSet::new();
    for line in lines() {
        if line.trim().is_empty() || line.starts_with(['!', '#']) {
            continue;
        }
        match parse_line(line, numeric) {
            Ok(word) if seen.insert(word.clone()) => parsed.words.push(word),
            Ok(_) => parsed.duplicates += 1,
            Err(reason) => *parsed.excluded.entry(reason).or_default() += 1,
        }
    }
    parsed
}

pub fn atok_rejects(reading: &str) -> Option<&'static str> {
    const VOICED: &str = "がぎぐげござじずぜぞだぢづでどばびぶべぼぱぴぷぺぽゔ";
    let length: usize = reading
        .chars()
        .map(|c| if VOICED.contains(c) { 2 } else { 1 })
        .sum();
    if reading.starts_with('ー') {
        Some("reading_starts_with_long_vowel")
    } else if length > 32 {
        Some("reading_too_long")
    } else {
        None
    }
}

pub fn generate(format: Format, words: &[Word]) -> Vec<u8> {
    let mut text = String::from(match format {
        Format::MicrosoftIme => {
            "!Microsoft IME Dictionary Tool\r\n!Version:\r\n!Format:WORDLIST\r\n\
             !User Dictionary Name: Verbivium\r\n!Output File Name:\r\n!DateTime:\r\n\r\n"
        }
        Format::Google => "",
        Format::Atok => "!!ATOK_TANGO_TEXT_HEADER_1\r\n",
    });
    for word in words {
        let (_, microsoft, google, atok) = POS_NAMES[word.pos as usize];
        let (reading, pos) = match format {
            Format::MicrosoftIme => (word.reading.clone(), microsoft),
            Format::Google => (word.reading.clone(), google),
            Format::Atok => (word.reading.replace('ゔ', "う゛"), atok),
        };
        text.extend([&reading, "\t", &word.surface, "\t", pos]);
        if format == Format::Google {
            text.push('\t');
        }
        text.push_str("\r\n");
    }
    match format {
        Format::Google => [b"\xEF\xBB\xBF", text.as_bytes()].concat(),
        Format::MicrosoftIme | Format::Atok => std::iter::once(0xFEFF)
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect(),
    }
}
