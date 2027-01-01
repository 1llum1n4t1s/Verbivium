use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use verbivium_core::release::hex;
use worker::wasm_bindgen::JsValue;
use worker::{D1Database, D1PreparedStatement, Headers, Request, Response};

#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub code: &'static str,
    pub detail: String,
    pub allow: Option<&'static str>,
}

impl ApiError {
    pub fn new(status: u16, code: &'static str, detail: impl Into<String>) -> ApiError {
        ApiError {
            status,
            code,
            detail: detail.into(),
            allow: None,
        }
    }

    pub fn not_allowed(allow: &'static str) -> ApiError {
        ApiError {
            allow: Some(allow),
            ..ApiError::new(405, "invalid_request", "この方法は使えません")
        }
    }

    pub fn invalid(detail: impl Into<String>) -> ApiError {
        ApiError::new(422, "invalid_request", detail)
    }

    pub fn not_found() -> ApiError {
        ApiError::new(404, "not_found", "見つかりません")
    }
}

impl From<worker::Error> for ApiError {
    fn from(error: worker::Error) -> ApiError {
        worker::console_error!("{error}");
        ApiError::new(500, "internal", "サーバー側で失敗しました")
    }
}

pub type Result<T> = std::result::Result<T, ApiError>;

pub fn text(value: &str) -> JsValue {
    JsValue::from_str(value)
}

pub fn number(value: i64) -> JsValue {
    JsValue::from_f64(value as f64)
}

pub fn statement(db: &D1Database, sql: &str, args: &[JsValue]) -> Result<D1PreparedStatement> {
    Ok(db.prepare(sql).bind(args)?)
}

pub async fn rows<T: DeserializeOwned>(
    db: &D1Database,
    sql: &str,
    args: &[JsValue],
) -> Result<Vec<T>> {
    Ok(statement(db, sql, args)?.all().await?.results()?)
}

pub async fn row<T: DeserializeOwned>(
    db: &D1Database,
    sql: &str,
    args: &[JsValue],
) -> Result<Option<T>> {
    Ok(rows(db, sql, args).await?.into_iter().next())
}

pub async fn execute(db: &D1Database, sql: &str, args: &[JsValue]) -> Result<()> {
    statement(db, sql, args)?.run().await?;
    Ok(())
}

pub fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| ApiError::new(500, "internal", "乱数を作れません"))?;
    Ok(bytes)
}

pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_cursor(cursor: &str) -> Result<String> {
    URL_SAFE_NO_PAD
        .decode(cursor)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| ApiError::invalid("cursor が正しくありません"))
}

pub fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        if first == b'%' {
            let pair = tail.get(..2)?;
            let pair = std::str::from_utf8(pair).ok()?;
            bytes.push(u8::from_str_radix(pair, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(first);
            rest = tail;
        }
    }
    String::from_utf8(bytes).ok()
}

fn headers(pairs: &[(&str, &str)]) -> Result<Headers> {
    let headers = Headers::new();
    for (name, value) in pairs {
        headers.set(name, value)?;
    }
    Ok(headers)
}

pub fn response(status: u16, body: Vec<u8>, pairs: &[(&str, &str)]) -> Result<Response> {
    let base = if status == 304 || status == 204 {
        Response::empty()?
    } else {
        Response::from_bytes(body)?
    };
    Ok(base.with_status(status).with_headers(headers(pairs)?))
}

fn body<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| ApiError::new(500, "internal", "応答を作れません"))
}

pub fn private_json<T: Serialize>(status: u16, value: &T) -> Result<Response> {
    response(
        status,
        body(value)?,
        &[
            ("Content-Type", "application/json; charset=utf-8"),
            ("Cache-Control", "no-store"),
        ],
    )
}

pub fn cached_json<T: Serialize>(req: &Request, max_age: u32, value: &T) -> Result<Response> {
    let bytes = body(value)?;
    let etag = format!("W/\"{}\"", &hex(&Sha256::digest(&bytes))[..32]);
    let cache = format!("public, max-age={max_age}");
    let unchanged = req
        .headers()
        .get("If-None-Match")?
        .is_some_and(|value| value == etag);
    response(
        if unchanged { 304 } else { 200 },
        bytes,
        &[
            ("Content-Type", "application/json; charset=utf-8"),
            ("Cache-Control", &cache),
            ("ETag", &etag),
        ],
    )
}

pub fn problem(error: &ApiError) -> worker::Result<Response> {
    let value = serde_json::json!({
        "type": format!("https://verbivium.com/docs/api/errors#{}", error.code),
        "title": error.code,
        "status": error.status,
        "code": error.code,
        "detail": error.detail,
    });
    let headers = Headers::new();
    headers.set("Content-Type", "application/problem+json")?;
    headers.set("Cache-Control", "no-store")?;
    if error.status == 429 {
        headers.set("Retry-After", "60")?;
    }
    if let Some(allow) = error.allow {
        headers.set("Allow", allow)?;
    }
    Ok(Response::from_bytes(value.to_string().into_bytes())?
        .with_status(error.status)
        .with_headers(headers))
}
