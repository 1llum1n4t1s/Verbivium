//! Google ログイン（OpenID Connect）とセッション。code・トークン・Cookie の値はログに出さない。

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use verbivium_core::auth::{
    Claims, cookie_name, cookie_value, is_local, return_path, set_cookie, subject, test_base,
};
use verbivium_core::release::hex;
use worker::url::form_urlencoded::Serializer;
use worker::{D1Database, Env, Fetch, Headers, Method, Request, RequestInit, Response, Url};

use crate::http::{ApiError, Result, encode, random_bytes, response, row, statement, text};
use crate::write::{NOW, secret, source_hash};

const SESSION: &str = "vb_session";
const LOGIN: &str = "vb_login";
const SESSION_SECONDS: u32 = 30 * 24 * 60 * 60;
const LOGIN_SECONDS: u32 = 10 * 60;

#[derive(Deserialize)]
pub struct User {
    pub id: String,
    pub created_at: String,
}

impl User {
    /// 画面が下書きの持ち主を見分けるための値。内部の ID は出さない。
    pub fn key(&self) -> String {
        token_hash(&format!("draft-owner:{}", self.id))
    }
}

fn local(req: &Request) -> Result<bool> {
    let url = req.url()?;
    Ok(is_local(url.scheme(), url.host_str().unwrap_or_default()))
}

fn cookie(req: &Request, name: &str) -> Result<Option<String>> {
    let name = cookie_name(name, local(req)?);
    Ok(req
        .headers()
        .get("Cookie")?
        .and_then(|header| cookie_value(&header, &name).map(str::to_string)))
}

/// 認可の画面とトークンの窓口。手元の確認だけ、偽の Google に向けられる。
fn endpoints(req: &Request, env: &Env) -> Result<(String, String)> {
    let value = env.var("AUTH_TEST_BASE").ok().map(|v| v.to_string());
    Ok(match test_base(local(req)?, value.as_deref()) {
        Some(base) => (format!("{base}/o/oauth2/v2/auth"), format!("{base}/token")),
        None => (
            "https://accounts.google.com/o/oauth2/v2/auth".to_string(),
            "https://oauth2.googleapis.com/token".to_string(),
        ),
    })
}

fn callback_url(req: &Request) -> Result<String> {
    Ok(format!(
        "{}/api/site/auth/google/callback",
        req.url()?.origin().ascii_serialization()
    ))
}

fn redirect(status: u16, location: &str, cookies: &[String]) -> Result<Response> {
    let headers = Headers::new();
    headers.set("Location", location)?;
    headers.set("Cache-Control", "no-store")?;
    // set では 2 本目が 1 本目を上書きする
    for value in cookies {
        headers.append("Set-Cookie", value)?;
    }
    Ok(Response::empty()?.with_status(status).with_headers(headers))
}

pub fn start(req: &Request, env: &Env) -> Result<Response> {
    let back = req
        .url()?
        .query_pairs()
        .find_map(|(key, value)| (key == "return").then(|| return_path(&value)))
        .unwrap_or("/me");
    let (Ok(client_id), Ok(_)) = (
        secret(env, "GOOGLE_CLIENT_ID"),
        secret(env, "GOOGLE_CLIENT_SECRET"),
    ) else {
        return redirect(302, &format!("{back}?login=unavailable"), &[]);
    };
    let state = encode(&random_bytes::<32>()?);
    let verifier = encode(&random_bytes::<32>()?);
    let nonce = encode(&random_bytes::<32>()?);
    let challenge = encode(&Sha256::digest(verifier.as_bytes()));
    let redirect_uri = callback_url(req)?;
    let location = Url::parse_with_params(
        &endpoints(req, env)?.0,
        &[
            ("response_type", "code"),
            ("scope", "openid"),
            ("client_id", &client_id),
            ("redirect_uri", &redirect_uri),
            ("state", &state),
            ("nonce", &nonce),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("prompt", "select_account"),
        ],
    )
    .map_err(|_| ApiError::new(500, "internal", "ログイン先を作れません"))?;
    let short = if back == "/submit" { "s" } else { "m" };
    let saved = format!("{state}.{verifier}.{nonce}.{short}");
    redirect(
        302,
        location.as_str(),
        &[set_cookie(LOGIN, &saved, LOGIN_SECONDS, local(req)?)],
    )
}

/// code をトークンに替えて、利用者 ID を返す。失敗の理由は利用者に区別させない。
async fn exchange(
    req: &Request,
    env: &Env,
    code: &str,
    verifier: &str,
    nonce: &str,
) -> Result<Option<String>> {
    let client_id = secret(env, "GOOGLE_CLIENT_ID")?;
    let client_secret = secret(env, "GOOGLE_CLIENT_SECRET")?;
    let form = Serializer::new(String::new())
        .append_pair("code", code)
        .append_pair("client_id", &client_id)
        .append_pair("client_secret", &client_secret)
        .append_pair("redirect_uri", &callback_url(req)?)
        .append_pair("grant_type", "authorization_code")
        .append_pair("code_verifier", verifier)
        .finish();
    let headers = Headers::new();
    headers.set("Content-Type", "application/x-www-form-urlencoded")?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_body(Some(text(&form)));
    let request = Request::new_with_init(&endpoints(req, env)?.1, &init)?;
    let mut answer = Fetch::Request(request).send().await?;
    if answer.status_code() != 200 {
        worker::console_error!("ログインのトークン交換に失敗: {}", answer.status_code());
        return Ok(None);
    }
    #[derive(Deserialize)]
    struct Token {
        id_token: String,
    }
    let claims = serde_json::from_str::<Token>(&answer.text().await?)
        .ok()
        .and_then(|token| {
            let payload = token.id_token.split('.').nth(1)?;
            let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
            serde_json::from_slice::<Claims>(&bytes).ok()
        });
    let now = (worker::Date::now().as_millis() / 1000) as i64;
    Ok(claims.and_then(|c| subject(&c, &client_id, nonce, now).map(str::to_string)))
}

/// 利用者が無ければ作り、新しいセッションの Cookie の値を返す。
async fn open_session(db: &D1Database, sub: &str, old: Option<String>) -> Result<String> {
    let id = hex(&random_bytes::<16>()?);
    let token = encode(&random_bytes::<32>()?);
    let mut statements = vec![
        statement(
            db,
            &format!(
                "INSERT INTO users (id, google_sub, created_at) VALUES (?1, ?2, {NOW}) ON CONFLICT(google_sub) DO NOTHING"
            ),
            &[text(&id), text(sub)],
        )?,
        statement(
            db,
            &format!(
                "INSERT INTO sessions (token_hash, user_id, created_at, expires_at) SELECT ?1, id, {NOW}, strftime('%Y-%m-%dT%H:%M:%SZ','now','+30 days') FROM users WHERE google_sub = ?2"
            ),
            &[text(&token_hash(&token)), text(sub)],
        )?,
    ];
    if let Some(old) = old {
        statements.push(delete_session(db, &old)?);
    }
    db.batch(statements).await?;
    Ok(token)
}

fn token_hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

fn delete_session(db: &D1Database, token: &str) -> Result<worker::D1PreparedStatement> {
    statement(
        db,
        "DELETE FROM sessions WHERE token_hash = ?1",
        &[text(&token_hash(token))],
    )
}

/// 画面の遷移で開く URL なので、途中の失敗も JSON にせず、戻り先の画面へ返す。
pub async fn callback(req: &Request, env: &Env) -> Result<Response> {
    let saved = cookie(req, LOGIN).ok().flatten().unwrap_or_default();
    let back = if saved.ends_with(".s") {
        "/submit"
    } else {
        "/me"
    };
    match complete(req, env, &saved, back).await {
        Ok(done) => Ok(done),
        Err(error) => {
            // 内部の失敗の内容は、`ApiError` を作るときに記録している
            worker::console_error!("ログインに失敗: {}", error.code);
            redirect(303, &format!("{back}?login=failed"), &[])
        }
    }
}

async fn complete(req: &Request, env: &Env, saved: &str, back: &str) -> Result<Response> {
    let key = format!("login:{}", source_hash(req, env)?);
    crate::throttle(env, "WRITE_LIMIT", key).await?;
    let db = env.d1("DB")?;
    let query: HashMap<String, String> = req.url()?.query_pairs().into_owned().collect();
    let mut parts = saved.split('.');
    let (Some(state), Some(verifier), Some(nonce), Some(_)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return redirect(303, "/me?login=expired", &[]);
    };
    if query.contains_key("error") {
        return redirect(303, &format!("{back}?login=cancelled"), &[]);
    }
    let failed = format!("{back}?login=failed");
    // state が違うときは Cookie を残す（別のタブで進めている手続きを壊さない）
    if query.get("state").map(String::as_str) != Some(state) {
        return redirect(303, &failed, &[]);
    }
    let local = local(req)?;
    let done = set_cookie(LOGIN, "", 0, local);
    let code = query.get("code").map(String::as_str).unwrap_or_default();
    let Some(sub) = exchange(req, env, code, verifier, nonce).await? else {
        return redirect(303, &failed, &[done]);
    };
    let token = open_session(&db, &sub, cookie(req, SESSION)?).await?;
    redirect(
        303,
        back,
        &[set_cookie(SESSION, &token, SESSION_SECONDS, local), done],
    )
}

pub async fn current(req: &Request, db: &D1Database) -> Result<Option<User>> {
    let Some(token) = cookie(req, SESSION)? else {
        return Ok(None);
    };
    row(
        db,
        &format!(
            "SELECT u.id, u.created_at FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ?1 AND s.expires_at > {NOW}"
        ),
        &[text(&token_hash(&token))],
    )
    .await
}

pub fn login_required() -> ApiError {
    ApiError::new(401, "login_required", "ログインしてください")
}

pub async fn require(req: &Request, db: &D1Database) -> Result<User> {
    current(req, db).await?.ok_or_else(login_required)
}

/// 中身の無い応答を返し、セッションの Cookie を消す。
pub fn signed_out(req: &Request) -> Result<Response> {
    let done = response(204, Vec::new(), &[("Cache-Control", "no-store")])?;
    done.headers()
        .append("Set-Cookie", &set_cookie(SESSION, "", 0, local(req)?))?;
    Ok(done)
}

pub async fn logout(req: &Request, db: &D1Database) -> Result<Response> {
    if let Some(token) = cookie(req, SESSION)? {
        delete_session(db, &token)?.run().await?;
    }
    signed_out(req)
}
