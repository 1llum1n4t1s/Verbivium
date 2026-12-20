//! 公開中のタグから sitemap.xml を作る。タグは後から増えるので、静的なファイルにしない。

use serde::Deserialize;
use worker::{Env, Response};

use crate::http::{Result, response, rows};

const ORIGIN: &str = "https://verbivium.com";

#[derive(Deserialize)]
struct Tag {
    slug: String,
    updated_at: String,
}

/// パスの 1 区切りに使える形にする。XML の特別な文字もここで無くなる。
fn encode(segment: &str) -> String {
    segment
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub async fn sitemap(env: &Env) -> Result<Response> {
    let db = env.d1("DB")?;
    // 配布ファイルのあるタグだけを載せる
    let tags: Vec<Tag> = rows(
        &db,
        "SELECT slug, updated_at FROM tags t WHERE status = 'public' AND alias_of IS NULL AND EXISTS (SELECT 1 FROM tag_releases r WHERE r.tag_id = t.id) ORDER BY id LIMIT 49000",
        &[],
    )
    .await?;
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    for path in ["/", "/terms", "/privacy", "/developers"] {
        xml.push_str(&format!("<url><loc>{ORIGIN}{path}</loc></url>\n"));
    }
    for tag in tags {
        xml.push_str(&format!(
            "<url><loc>{ORIGIN}/tags/{}</loc><lastmod>{}</lastmod></url>\n",
            encode(&tag.slug),
            tag.updated_at
        ));
    }
    xml.push_str("</urlset>\n");
    response(
        200,
        xml.into_bytes(),
        &[
            ("Content-Type", "application/xml; charset=utf-8"),
            ("Cache-Control", "public, max-age=3600"),
        ],
    )
}
