//! Nuntius（LLM の中継）の呼び出し。サーバー用の鍵で短命の認証を受けて、1 回ずつ尋ねる。

use std::time::Duration;

use futures_util::future::{Either, select};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use worker::{AbortController, Delay, Env, Fetch, Headers, Method, Request, RequestInit};

use crate::http::{ApiError, Result, text};
use crate::write::secret;

/// 判定に使うモデル系列。版は Nuntius 側が最新にする。
const MODEL: &str = "haiku";
/// 出力の上限。考える分も含まれるので、判定の行より大きく取る。
const MAX_TOKENS: u32 = 8000;
const TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Deserialize)]
pub struct Reply {
    pub text: String,
    #[serde(rename = "stopReason")]
    pub stop_reason: Option<String>,
    /// 実際に応答したモデル。
    #[serde(skip)]
    pub model: String,
}

pub struct Nuntius {
    base: String,
    key: String,
    token: String,
}

fn unavailable(detail: impl Into<String>) -> ApiError {
    ApiError::new(502, "unavailable", detail)
}

/// 返すのは、状態コード、応答したモデル、成功したときの本文。失敗の本文はログに出さない。
async fn post<T: DeserializeOwned>(
    url: &str,
    token: Option<&str>,
    body: &Value,
) -> Result<(u16, String, Option<T>)> {
    let headers = Headers::new();
    headers.set("Content-Type", "application/json")?;
    if let Some(token) = token {
        headers.set("Authorization", &format!("Bearer {token}"))?;
    }
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_body(Some(text(&body.to_string())));
    let request = Request::new_with_init(url, &init)?;
    let controller = AbortController::default();
    let signal = controller.signal();
    let call = async {
        let mut response = Fetch::Request(request).send_with_signal(&signal).await?;
        let status = response.status_code();
        let model = response
            .headers()
            .get("x-hikyaku-model")?
            .unwrap_or_default();
        let value = if status == 200 {
            Some(response.json().await?)
        } else {
            None
        };
        Ok::<_, worker::Error>((status, model, value))
    };
    match select(Box::pin(call), Delay::from(TIMEOUT)).await {
        Either::Left((result, _)) => Ok(result?),
        Either::Right(_) => {
            controller.abort();
            Err(unavailable("Nuntius の応答がありません"))
        }
    }
}

async fn session(base: &str, key: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Session {
        token: String,
    }
    let url = format!("{base}/session");
    let (status, _, value) = post::<Session>(&url, None, &json!({ "serviceKey": key })).await?;
    value
        .map(|s| s.token)
        .ok_or_else(|| unavailable(format!("Nuntius の認証に失敗: {status}")))
}

impl Nuntius {
    pub async fn connect(env: &Env) -> Result<Nuntius> {
        let base = env.var("NUNTIUS_BASE_URL")?.to_string();
        let key = secret(env, "NUNTIUS_SERVICE_KEY")?;
        let token = session(&base, &key).await?;
        Ok(Nuntius { base, key, token })
    }

    /// 失敗は、検査を打ち切る理由になるもの（通信、認証、上限、設定の誤り）。
    pub async fn chat(&mut self, system: &str, message: &str) -> Result<Reply> {
        let url = format!("{}/chat", self.base);
        let body = json!({
            "model": MODEL,
            "system": system,
            "messages": [{ "role": "user", "content": message }],
            "maxTokens": MAX_TOKENS,
            "effort": "medium",
            "stream": false,
        });
        let mut result = post::<Reply>(&url, Some(&self.token), &body).await?;
        if result.0 == 401 {
            self.token = session(&self.base, &self.key).await?;
            result = post::<Reply>(&url, Some(&self.token), &body).await?;
        }
        let (status, model, reply) = result;
        let mut reply = reply.ok_or_else(|| unavailable(format!("Nuntius が失敗: {status}")))?;
        reply.model = model;
        Ok(reply)
    }
}
