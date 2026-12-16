use verbivium_core::formats::{Format, atok_rejects, decode, generate, parse};
use verbivium_core::{Pos, Word, widen_kana};

fn word(reading: &str, surface: &str, pos: Pos) -> Word {
    Word {
        reading: reading.into(),
        surface: surface.into(),
        pos,
    }
}

#[test]
fn half_width_kana_becomes_full_width() {
    for (input, expected) in [
        ("ｱｲｳｴｵﾜｦﾝ", "アイウエオワヲン"),
        ("ｶﾞｯｺｳ", "ガッコウ"),
        ("ﾊﾟﾋﾞﾎﾟ", "パビポ"),
        ("ｳﾞｧ･ｰ", "ヴァ・ー"),
        ("か\u{3099}は\u{309C}ウ゛", "がぱヴ"),
        ("あ゛ﾞﾟ", "あ゛ﾞﾟ"),
        ("ABC漢", "ABC漢"),
    ] {
        assert_eq!(widen_kana(input), expected, "{input}");
    }
}

#[test]
fn every_format_reads_back_what_it_writes() {
    let mut words: Vec<Word> = Pos::ALL
        .iter()
        .enumerate()
        .map(|(i, pos)| word("てすと", &format!("語{i}"), *pos))
        .collect();
    words.push(word("ゔぃおら", "弦楽", Pos::Noun));
    for (format, bom) in [
        (Format::MicrosoftIme, &b"\xFF\xFE"[..]),
        (Format::Google, &b"\xEF\xBB\xBF"[..]),
        (Format::Atok, &b"\xFF\xFE"[..]),
    ] {
        let bytes = generate(format, &words);
        assert!(bytes.starts_with(bom), "{format:?}");
        let parsed = parse(&decode(&bytes).unwrap());
        assert_eq!(parsed.words, words, "{format:?}");
        assert!(parsed.excluded.is_empty(), "{format:?}");
    }
}

#[test]
fn unusable_and_private_lines_are_counted_and_comments_are_dropped() {
    let parsed = parse(
        "!Microsoft IME Dictionary Tool\r\nらいと\t雷斗\t地名\t秘密のメモ\r\nらいと\t雷斗\t地名\r\n\
         ばつ\t罰\t抑制単語\r\nはしる\t走る\tら行五段\r\nなぞ\t謎\tなぞ品詞\r\nあ\r\n\
         でんわ\t090-1234-5678\t名詞\r\nめーる\ta@example.com\t名詞\r\nじゅうしょ\t〒100-0001\t名詞\r\n\
         れんらく\t連絡\t名詞\t03(1234)5678\r\nabc\t英\t名詞\r\n",
    );
    assert_eq!(parsed.words, [word("らいと", "雷斗", Pos::Place)]);
    assert_eq!(parsed.duplicates, 1);
    assert_eq!(parsed.excluded.values().sum::<usize>(), 9);
    assert_eq!(
        parsed.excluded["メールアドレス・電話番号・郵便番号らしい文字がある"],
        4
    );
}

#[test]
fn atok_limits_readings() {
    assert_eq!(atok_rejects(&"あ".repeat(32)), None);
    assert_eq!(atok_rejects(&"が".repeat(17)), Some("reading_too_long"));
    assert_eq!(atok_rejects("ーあ"), Some("reading_starts_with_long_vowel"));
}

#[test]
fn text_without_bom_is_utf8_or_shift_jis() {
    assert_eq!(decode("あ".as_bytes()).as_deref(), Some("あ"));
    assert_eq!(decode(b"\x82\xa0").as_deref(), Some("あ"));
    assert_eq!(decode(b"a\0b"), None);
}
