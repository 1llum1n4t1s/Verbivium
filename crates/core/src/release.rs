use std::collections::BTreeMap;
use std::io::{Cursor, Write};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::Word;
use crate::formats::{self, Format};

pub const WORDS_PER_PART: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Group {
    Open,
    BySa,
    Odbl,
    Gpl,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Open, Group::BySa, Group::Odbl, Group::Gpl];

    pub fn as_str(self) -> &'static str {
        match self {
            Group::Open => "open",
            Group::BySa => "by-sa",
            Group::Odbl => "odbl",
            Group::Gpl => "gpl",
        }
    }

    pub fn parse(text: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|group| group.as_str() == text)
    }

    pub fn of_license(id: &str) -> Option<Group> {
        match id {
            "CC0-1.0" | "JP-POST" => Some(Group::Open),
            "CC-BY-SA-4.0" => Some(Group::BySa),
            "ODbL-1.0" => Some(Group::Odbl),
            GPL_ID => Some(Group::Gpl),
            _ => None,
        }
    }
}

const GPL_ID: &str = "GPL-2.0-only";
const GPL_TEXT: &str = include_str!("../licenses/GPL-2.0.txt");

pub fn license_url(id: &str) -> &'static str {
    match id {
        "CC0-1.0" => "https://creativecommons.org/publicdomain/zero/1.0/",
        "JP-POST" => "https://www.post.japanpost.jp/service/search/zipcode/download/readme.html",
        "CC-BY-SA-4.0" => "https://creativecommons.org/licenses/by-sa/4.0/",
        "ODbL-1.0" => "https://opendatacommons.org/licenses/odbl/1-0/",
        GPL_ID => "https://www.gnu.org/licenses/old-licenses/gpl-2.0.html",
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
        for part in [
            &source.name,
            &source.url,
            &source.license_id,
            &source.attribution,
            &source.notice,
        ] {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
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
        if id == GPL_ID {
            text.push_str("全文は、同梱の GPL-2.0.txt です。\r\n\r\n");
        }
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
    if sources.iter().any(|source| source.license_id == GPL_ID) {
        zip.start_file("GPL-2.0.txt", options)?;
        zip.write_all(GPL_TEXT.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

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
            #[derive(Serialize)]
            struct Words<'a> {
                format_version: u8,
                tag: &'a str,
                version: i64,
                words: &'a [&'a Entry],
            }
            let json = Words {
                format_version: 1,
                tag,
                version,
                words: entries,
            };
            let bytes = serde_json::to_vec(&json).expect("文字列と整数だけなので失敗しない");
            return ("words.json".into(), bytes);
        }
    };
    let words: Vec<Word> = entries.iter().map(|entry| entry.word.clone()).collect();
    (format!("{format}.txt"), formats::generate(ime, &words))
}

pub fn build(
    tag: &str,
    version: i64,
    entries: &[Entry],
    sources: &[Source],
) -> zip::result::ZipResult<Vec<File>> {
    let mut files = Vec::new();
    for format in FORMAT_NAMES {
        let (kept, excluded) = usable(format, entries);
        let parts: Vec<&[&Entry]> = if kept.is_empty() && !excluded.is_empty() {
            vec![&[]]
        } else {
            kept.chunks(WORDS_PER_PART).collect()
        };
        for (index, part) in parts.into_iter().enumerate() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_format_that_rejects_every_word_still_reports_why() {
        let entry = Entry {
            id: 1,
            word: Word {
                reading: "ーあ".into(),
                surface: "語".into(),
                pos: crate::Pos::Noun,
            },
        };
        let files = build("名前", 1, &[entry], &[]).unwrap();
        let counts: Vec<(&str, usize, usize)> = files
            .iter()
            .map(|f| (f.format, f.word_count, f.excluded.len()))
            .collect();
        for format in FORMAT_NAMES {
            let empty = format == "atok";
            let expected = (format, usize::from(!empty), usize::from(empty));
            assert!(counts.contains(&expected), "{counts:?}");
        }
        assert!(build("名前", 1, &[], &[]).unwrap().is_empty());
    }

    #[test]
    fn fingerprint_covers_every_value_in_sources_text() {
        let source = Source {
            name: "名前".into(),
            url: "https://example.com".into(),
            license_id: "CC0-1.0".into(),
            attribution: "表示".into(),
            notice: "説明".into(),
        };
        let base = fingerprint(&[], std::slice::from_ref(&source));
        let changes: [fn(&mut Source); 5] = [
            |s| s.name.push('x'),
            |s| s.url.push('x'),
            |s| s.license_id.push('x'),
            |s| s.attribution.push('x'),
            |s| s.notice.push('x'),
        ];
        for (index, change) in changes.iter().enumerate() {
            let mut changed = source.clone();
            change(&mut changed);
            assert_ne!(fingerprint(&[], &[changed]), base, "{index}");
        }
    }
}
