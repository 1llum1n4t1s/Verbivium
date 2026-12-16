//! タグの版の配布ファイル（ZIP）を作る。

use std::collections::BTreeMap;
use std::io::{Cursor, Write};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::Word;
use crate::formats::{self, Format};

/// 1 ファイルの語数の上限。超えるタグは分割する。
pub const WORDS_PER_PART: usize = 100_000;

/// ライセンスの違う語を同じファイルに混ぜないためのまとまり。並びは優先順。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Group {
    Open,
    BySa,
    Odbl,
}

impl Group {
    pub fn as_str(self) -> &'static str {
        match self {
            Group::Open => "open",
            Group::BySa => "by-sa",
            Group::Odbl => "odbl",
        }
    }

    pub fn parse(text: &str) -> Option<Group> {
        [Group::Open, Group::BySa, Group::Odbl]
            .into_iter()
            .find(|group| group.as_str() == text)
    }

    /// 出典のライセンス ID が入るまとまり。知らない ID は配らない。
    pub fn of_license(id: &str) -> Option<Group> {
        match id {
            "CC0-1.0" | "JP-POST" => Some(Group::Open),
            "CC-BY-SA-4.0" => Some(Group::BySa),
            "ODbL-1.0" => Some(Group::Odbl),
            _ => None,
        }
    }
}

pub fn license_url(id: &str) -> &'static str {
    match id {
        "CC0-1.0" => "https://creativecommons.org/publicdomain/zero/1.0/",
        "JP-POST" => "https://www.post.japanpost.jp/service/search/zipcode/download/readme.html",
        "CC-BY-SA-4.0" => "https://creativecommons.org/licenses/by-sa/4.0/",
        "ODbL-1.0" => "https://opendatacommons.org/licenses/odbl/1-0/",
        _ => "",
    }
}

pub const FORMAT_NAMES: [&str; 4] = ["json", "microsoft-ime", "google", "atok"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: i64,
    #[serde(flatten)]
    pub word: Word,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    pub url: String,
    pub license_id: String,
    pub attribution: String,
    pub notice: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Excluded {
    pub reason: &'static str,
    pub count: usize,
}

#[derive(Debug)]
pub struct File {
    pub format: &'static str,
    pub part: usize,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub word_count: usize,
    pub excluded: Vec<Excluded>,
}

/// 版の内容が変わったかを比べる値。語と品詞と出典だけで決まる。
pub fn fingerprint(entries: &[Entry], sources: &[Source]) -> String {
    let mut hash = Sha256::new();
    for entry in entries {
        for part in [
            entry.word.reading.as_str(),
            &entry.word.surface,
            entry.word.pos.as_str(),
        ] {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
    }
    for source in sources {
        hash.update(source.name.as_bytes());
        hash.update([0]);
        hash.update(source.notice.as_bytes());
        hash.update([0]);
    }
    hex(&hash.finalize())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn license_text(sources: &[Source]) -> String {
    let mut ids: Vec<&str> = sources
        .iter()
        .map(|source| source.license_id.as_str())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let mut text = String::from("このファイルに含まれる語のライセンスは、次のとおりです。\r\n\r\n");
    for id in ids {
        text.push_str(&format!("{id}\r\n{}\r\n\r\n", license_url(id)));
    }
    text
}

fn sources_text(sources: &[Source]) -> String {
    sources
        .iter()
        .map(|s| {
            format!(
                "{}\r\nURL: {}\r\nライセンス: {}\r\n出典表示: {}\r\n{}\r\n\r\n",
                s.name, s.url, s.license_id, s.attribution, s.notice
            )
        })
        .collect()
}

fn zipped(name: &str, body: &[u8], sources: &[Source]) -> zip::result::ZipResult<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for (file, content) in [
        (name, body),
        ("LICENSE.txt", license_text(sources).as_bytes()),
        ("SOURCES.txt", sources_text(sources).as_bytes()),
    ] {
        zip.start_file(file, options)?;
        zip.write_all(content)?;
    }
    Ok(zip.finish()?.into_inner())
}

/// 書き出せる語と、除いた理由ごとの数に分ける。
fn usable<'a>(format: &str, entries: &'a [Entry]) -> (Vec<&'a Entry>, Vec<Excluded>) {
    let mut excluded = BTreeMap::new();
    let kept = entries
        .iter()
        .filter(|entry| {
            let reason = (format == "atok")
                .then(|| formats::atok_rejects(&entry.word.reading))
                .flatten();
            if let Some(reason) = reason {
                *excluded.entry(reason).or_insert(0) += 1;
            }
            reason.is_none()
        })
        .collect();
    let excluded = excluded
        .into_iter()
        .map(|(reason, count)| Excluded { reason, count })
        .collect();
    (kept, excluded)
}

fn body(format: &str, tag: &str, version: i64, entries: &[&Entry]) -> (String, Vec<u8>) {
    let ime = match format {
        "microsoft-ime" => Format::MicrosoftIme,
        "google" => Format::Google,
        "atok" => Format::Atok,
        _ => {
            let json = serde_json::json!({"format_version": 1, "tag": tag, "version": version, "words": entries});
            return ("words.json".into(), json.to_string().into_bytes());
        }
    };
    let words: Vec<Word> = entries.iter().map(|entry| entry.word.clone()).collect();
    (format!("{format}.txt"), formats::generate(ime, &words))
}

/// 1 まとまり分の全形式のファイルを作る。
pub fn build(
    tag: &str,
    version: i64,
    entries: &[Entry],
    sources: &[Source],
) -> zip::result::ZipResult<Vec<File>> {
    let mut files = Vec::new();
    for format in FORMAT_NAMES {
        let (kept, excluded) = usable(format, entries);
        for (index, part) in kept.chunks(WORDS_PER_PART).enumerate() {
            let (name, content) = body(format, tag, version, part);
            let bytes = zipped(&name, &content, sources)?;
            files.push(File {
                format,
                part: index + 1,
                sha256: hex(&Sha256::digest(&bytes)),
                bytes,
                word_count: part.len(),
                excluded: excluded.clone(),
            });
        }
    }
    Ok(files)
}
