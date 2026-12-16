//! 日本郵便の郵便番号データ（UTF-8 版の `utf_ken_all.csv`）から、D1 に流す SQL を作る。
//!
//! `verbivium-import <utf_ken_all.csv> <出力する SQL> [都道府県コード]`

use std::collections::BTreeSet;
use std::process::ExitCode;

use verbivium_core::{Pos, Word};

mod sql;

const PREFECTURES: [&str; 47] = [
    "北海道",
    "青森県",
    "岩手県",
    "宮城県",
    "秋田県",
    "山形県",
    "福島県",
    "茨城県",
    "栃木県",
    "群馬県",
    "埼玉県",
    "千葉県",
    "東京都",
    "神奈川県",
    "新潟県",
    "富山県",
    "石川県",
    "福井県",
    "山梨県",
    "長野県",
    "岐阜県",
    "静岡県",
    "愛知県",
    "三重県",
    "滋賀県",
    "京都府",
    "大阪府",
    "兵庫県",
    "奈良県",
    "和歌山県",
    "鳥取県",
    "島根県",
    "岡山県",
    "広島県",
    "山口県",
    "徳島県",
    "香川県",
    "愛媛県",
    "高知県",
    "福岡県",
    "佐賀県",
    "長崎県",
    "熊本県",
    "大分県",
    "宮崎県",
    "鹿児島県",
    "沖縄県",
];

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Row {
    /// 都道府県コード（1〜47）。
    pub prefecture: usize,
    pub word: Word,
}

#[derive(Debug, Default)]
pub struct Extracted {
    pub rows: BTreeSet<Row>,
    /// 読みがひらがなにできない町域（数字を含むものなど）の数。
    pub unreadable: usize,
}

/// 「（」から後ろの注記を外し、町域の名前でないものは `None` にする。
fn town<'a>(surface: &'a str, kana: &'a str) -> Option<(&'a str, &'a str)> {
    let surface = surface.split('（').next().unwrap_or_default();
    let kana = kana.split('（').next().unwrap_or_default();
    let not_a_name = surface == "以下に掲載がない場合"
        || surface.ends_with("の次に番地がくる場合")
        || surface.ends_with("一円") && surface != "一円"
        || surface.contains(['、', '〜', '「', '）']);
    (!surface.is_empty() && !not_a_name).then_some((surface, kana))
}

pub fn extract(csv: &str, only: Option<usize>) -> Result<Extracted, String> {
    let mut extracted = Extracted::default();
    // 長い町域は複数の行に分かれる。閉じ括弧が出るまでの続きの行は読まない
    let mut open = false;
    for (number, line) in csv.lines().enumerate() {
        let columns: Vec<&str> = line.split(',').map(|c| c.trim_matches('"')).collect();
        let [code, _, _, _, city_kana, town_kana, _, city, town_name, ..] = columns[..] else {
            return Err(format!("{} 行目の列が足りません", number + 1));
        };
        let prefecture: usize = code
            .get(..2)
            .and_then(|c| c.parse().ok())
            .filter(|c| (1..=47).contains(c))
            .ok_or_else(|| format!("{} 行目の団体コードが読めません", number + 1))?;
        let continuation = open;
        open = (open || town_name.contains('（')) && !town_name.contains('）');
        if only.is_some_and(|only| only != prefecture) {
            continue;
        }
        let mut names = vec![(city, city_kana)];
        if !continuation {
            names.extend(town(town_name, town_kana));
        }
        for (surface, kana) in names {
            match Word::normalized(kana, surface, Pos::Place) {
                Ok(word) => {
                    extracted.rows.insert(Row { prefecture, word });
                }
                Err(_) => extracted.unreadable += 1,
            }
        }
    }
    Ok(extracted)
}

fn run(args: &[String]) -> Result<String, String> {
    let [input, output, rest @ ..] = args else {
        return Err(
            "使い方: verbivium-import <utf_ken_all.csv> <出力する SQL> [都道府県コード]".into(),
        );
    };
    let only = match rest {
        [] => None,
        [code] => Some(
            code.parse()
                .ok()
                .filter(|c| (1..=47).contains(c))
                .ok_or("都道府県コードは 1〜47 です")?,
        ),
        _ => return Err("引数が多すぎます".into()),
    };
    let csv = std::fs::read_to_string(input).map_err(|e| format!("{input} を読めません: {e}"))?;
    let extracted = extract(&csv, only)?;
    if extracted.rows.is_empty() {
        return Err("取り込む語がありません".into());
    }
    std::fs::write(output, sql::generate(&extracted.rows, &PREFECTURES))
        .map_err(|e| format!("{output} に書けません: {e}"))?;
    Ok(format!(
        "{} 件（読みを作れず除いた数 {}）",
        extracted.rows.len(),
        extracted.unreadable
    ))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn towns_are_cleaned_and_unreadable_names_are_counted() {
        let line = |town: &str, kana: &str| {
            format!(
                "13101,\"100  \",\"1000000\",\"トウキョウト\",\"チヨダク\",\"{kana}\",\"東京都\",\"千代田区\",\"{town}\",0,0,0,0,0,0"
            )
        };
        let csv = [
            line("以下に掲載がない場合", "イカニケイサイガナイバアイ"),
            line(
                "大手町（次のビルを除く）",
                "オオテマチ（ツギノビルヲノゾク）",
            ),
            line("長い町（１丁目、", "ナガイマチ"),
            line("２丁目）", "ニチョウメ"),
            line("１番町", "１バンチョウ"),
        ]
        .join("\r\n");
        let extracted = extract(&csv, None).unwrap();
        let surfaces: Vec<&str> = extracted
            .rows
            .iter()
            .map(|r| r.word.surface.as_str())
            .collect();
        assert_eq!(surfaces, ["大手町", "千代田区", "長い町"]);
        assert_eq!(extracted.unreadable, 1);
        assert!(extract(&csv, Some(1)).unwrap().rows.is_empty());
        assert!(extract("1,2", None).is_err());
        assert!(extract(&line("町", "マチ").replacen("13101", "99999", 1), None).is_err());
    }
}
