use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};
use verbivium_core::release::hex;
use verbivium_core::{MAX_READING, Pos, Word, normalize_surface, to_hiragana, widen_kana};

use crate::sql;

const SOURCE: i64 = 3;
const TAG: &str = "医学";
const LICENSE: &str = "GPL-2.0-only";
const CHILDREN: [(&str, &[&str]); 4] = [
    (
        "病名・症状",
        &[
            "症",
            "病",
            "炎",
            "癌",
            "がん",
            "腫",
            "症候群",
            "障害",
            "不全",
            "中毒",
            "骨折",
            "麻痺",
            "潰瘍",
            "奇形",
            "痛",
            "梗塞",
            "腫瘍",
            "損傷",
            "熱傷",
            "出血",
            "膿瘍",
            "疾患",
            "脱臼",
            "ヘルニア",
            "貧血",
            "狭窄",
            "結核",
            "捻挫",
        ],
    ),
    (
        "医薬品",
        &[
            "薬",
            "剤",
            "錠",
            "マイシン",
            "シリン",
            "ワクチン",
            "注射液",
            "軟膏",
            "細粒",
            "シロップ",
            "点眼液",
            "クリーム",
        ],
    ),
    (
        "検査・治療",
        &["術", "療法", "検査", "造影", "撮影", "切除", "移植"],
    ),
    (
        "解剖・生理",
        &[
            "筋", "神経", "動脈", "静脈", "骨", "腺", "靱帯", "反射", "細胞", "心臓", "肝臓",
            "腎臓",
        ],
    ),
];

fn child(word: &Word) -> Option<&'static str> {
    CHILDREN
        .iter()
        .find(|(_, endings)| endings.iter().any(|end| word.surface.ends_with(end)))
        .map(|(name, _)| *name)
}

#[derive(Debug, Default)]
pub struct Extracted {
    pub words: BTreeSet<Word>,
    pub excluded: BTreeMap<&'static str, usize>,
    pub duplicates: usize,
}

fn reading(raw: &str) -> Option<String> {
    let narrow: String = raw
        .trim()
        .chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect();
    let reading = to_hiragana(&widen_kana(&narrow));
    let allowed = |c: char| {
        matches!(c, '\u{3041}'..='\u{3096}' | '・' | 'ー' | '、')
            || c.is_ascii_alphanumeric()
            || "-/()\".+".contains(c)
    };
    let usable = !reading.is_empty()
        && reading.chars().count() <= MAX_READING
        && reading.chars().all(allowed);
    usable.then_some(reading)
}

pub fn extract(tsv: &str) -> Result<Extracted, String> {
    let mut extracted = Extracted::default();
    for (number, line) in tsv.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let columns: Vec<&str> = line.split('\t').collect();
        let [kana, surface, pos] = columns[..] else {
            return Err(format!("{} 行目の列の数が違います", number + 1));
        };
        let pos = match pos {
            "名詞" | "名詞サ変" => Pos::Noun,
            "固有名詞" => Pos::ProperNoun,
            "短縮よみ" => Pos::ShortReading,
            "サジェストのみ" => {
                *extracted.excluded.entry("サジェストのみ").or_default() += 1;
                continue;
            }
            "抑制単語" => {
                *extracted.excluded.entry("抑制単語").or_default() += 1;
                continue;
            }
            other => return Err(format!("{} 行目の品詞「{other}」は未対応です", number + 1)),
        };
        let word = match (reading(kana), normalize_surface(surface)) {
            (Some(reading), Ok(surface)) => Word {
                reading,
                surface,
                pos,
            },
            (None, _) => {
                *extracted
                    .excluded
                    .entry("読みに使えない字がある")
                    .or_default() += 1;
                continue;
            }
            (_, Err(_)) => {
                *extracted
                    .excluded
                    .entry("語句に使えない字がある")
                    .or_default() += 1;
                continue;
            }
        };
        if !extracted.words.insert(word) {
            extracted.duplicates += 1;
        }
    }
    Ok(extracted)
}

#[derive(Debug)]
pub struct Manifest {
    pub version: String,
    pub source_url: String,
}

pub fn manifest(json: &str, tsv: &[u8]) -> Result<Manifest, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("目録を読めません: {e}"))?;
    if value["schema_version"] != 1 {
        return Err("目録の schema_version が 1 ではありません".into());
    }
    if value["license"] != LICENSE {
        return Err(format!("目録のライセンスが {LICENSE} ではありません"));
    }
    let digest = hex(&Sha256::digest(tsv));
    let listed = value["files"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|file| file["name"] == "DMiME.tsv" && file["sha256"] == digest.as_str());
    if !listed {
        return Err("DMiME.tsv の SHA-256 が目録と違います".into());
    }
    let field = |name: &str| {
        value[name]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("目録に {name} がありません"))
    };
    Ok(Manifest {
        version: field("version")?,
        source_url: field("source_url")?,
    })
}

fn target(manifest: &Manifest) -> sql::Target {
    let Manifest {
        version,
        source_url,
    } = manifest;
    let marker = format!("版 {version}（");
    let text = format!(
        "Copyright (C) 2016 Kmm, Project DMiME / Copyright (C) 2026- colloid。\
{marker}ソース: {source_url} ）の DMiME.tsv から読み・表記・品詞を抽出し、Verbivium の形式に変換したものです\
（サジェストのみ・抑制単語などは除いています。変換日: {{date}}）。{LICENSE} で配布します。無保証です。"
    );
    sql::Target {
        source: SOURCE,
        tag: TAG,
        child,
        notice: Some(sql::Notice { marker, text }),
    }
}

pub fn run(args: &[String]) -> Result<String, String> {
    let [list, input, output] = args else {
        return Err(
            "使い方: verbivium-import dmime <dmime-manifest.json> <DMiME.tsv> <出力する SQL>"
                .into(),
        );
    };
    let read =
        |path: &str| std::fs::read_to_string(path).map_err(|e| format!("{path} を読めません: {e}"));
    let tsv = read(input)?;
    let manifest = manifest(&read(list)?, tsv.as_bytes())?;
    let extracted = extract(&tsv)?;
    if extracted.words.is_empty() {
        return Err("取り込む語がありません".into());
    }
    std::fs::write(output, sql::generate(&extracted.words, &target(&manifest)))
        .map_err(|e| format!("{output} に書けません: {e}"))?;
    let excluded: Vec<String> = extracted
        .excluded
        .iter()
        .map(|(reason, count)| format!("{reason} {count}"))
        .collect();
    Ok(format!(
        "版 {}: {} 件（除いた数: {}。重複 {}）",
        manifest.version,
        extracted.words.len(),
        excluded.join("、"),
        extracted.duplicates
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_keep_alphanumerics_and_unusable_rows_are_counted() {
        let tsv = [
            "# 注釈",
            "",
            "アルファ１ＡＴ\tα1-AT\t名詞",
            "あるふぁ1AT\tα1-AT\t名詞サ変",
            "c\"\tC”\t固有名詞",
            "(H5N1)/1.0+2-、・ー\t記号\t短縮よみ",
            "あ\t亜\tサジェストのみ",
            "い\t胃\t抑制単語",
            "う #\t鵜\t名詞",
            "\t空\t名詞",
            "え\t絵\u{15}\t名詞",
        ]
        .join("\r\n");
        let extracted = extract(&tsv).unwrap();
        let words: Vec<(&str, &str, Pos)> = extracted
            .words
            .iter()
            .map(|w| (w.reading.as_str(), w.surface.as_str(), w.pos))
            .collect();
        assert_eq!(
            words,
            [
                ("(H5N1)/1.0+2-、・ー", "記号", Pos::ShortReading),
                ("c\"", "C”", Pos::ProperNoun),
                ("あるふぁ1AT", "α1-AT", Pos::Noun),
            ]
        );
        assert_eq!(extracted.duplicates, 1);
        assert_eq!(
            extracted.excluded,
            BTreeMap::from([
                ("サジェストのみ", 1),
                ("抑制単語", 1),
                ("読みに使えない字がある", 2),
                ("語句に使えない字がある", 1),
            ])
        );
        assert_eq!(
            extract(&format!("{}\t長\t名詞", "a".repeat(MAX_READING + 1)))
                .unwrap()
                .excluded["読みに使えない字がある"],
            1
        );
        assert!(extract("あ\t亜").is_err());
        assert!(extract("あ\t亜\t名詞\t余り").is_err());
        assert!(extract("あ\t亜\t動詞").is_err());
    }
}
