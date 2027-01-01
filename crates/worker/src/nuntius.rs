use std::time::Duration;

use futures_util::future::{Either, select};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use worker::{
    AbortController, Delay, Env, Fetch, Headers, Method, Request, RequestInit, console_error,
};

use crate::http::{ApiError, Result, text};
use crate::write::secret;

const MODEL: &str = "haiku";
const MAX_TOKENS: u32 = 8000;
const TIMEOUT: Duration = Duration::from_secs(90);
const TIMED_OUT: u16 = 504;

#[derive(Deserialize)]
pub struct Reply {
    pub text: String,
    #[serde(rename = "stopReason")]
    pub stop_reason: Option<String>,
    #[serde(skip)]
    pub model: String,
}

pub struct Nuntius {
    base: String,
    key: String,
    token: String,
    limit_logged: bool,
}

#[derive(Deserialize)]
struct Refusal {
    reason: String,
    limit: Option<u64>,
    used: Option<u64>,
    requested: Option<u64>,
}

impl Refusal {
    fn monthly_limit(&self) -> Option<String> {
        let (kind, unit) = match self.reason.as_str() {
            "monthly_request_limit" => ("回数", "回"),
            "monthly_token_limit" => ("トークン", "トークン"),
            _ => return None,
        };
        let mut message = format!("AI 検査の月の上限に達しました（{kind}）:");
        for (label, value) in [
            ("上限", self.limit),
            ("使用済み", self.used),
            ("今回の予約", self.requested),
        ] {
            if let Some(value) = value {
                message += &format!(" {label} {value} {unit}、");
            }
        }
        message += " 翌月 1 日 0 時（UTC）に再開します";
        Some(message)
    }
}

struct Answer<T> {
    status: u16,
    model: String,
    value: Option<T>,
    refusal: Option<Refusal>,
}

fn unavailable(detail: impl Into<String>) -> ApiError {
    ApiError::new(502, "unavailable", detail)
}

pub struct Failure {
    pub error: ApiError,
    pub divisible: bool,
}

impl From<ApiError> for Failure {
    fn from(error: ApiError) -> Self {
        Failure {
            error,
            divisible: false,
        }
    }
}

async fn post<T: DeserializeOwned>(
    url: &str,
    token: Option<&str>,
    body: &Value,
) -> Result<Answer<T>> {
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
        let refusal = if status == 429 {
            response.json().await.ok()
        } else {
            None
        };
        Ok::<_, worker::Error>(Answer {
            status,
            model,
            value,
            refusal,
        })
    };
    match select(Box::pin(call), Delay::from(TIMEOUT)).await {
        Either::Left((result, _)) => Ok(result?),
        Either::Right(_) => {
            controller.abort();
            Ok(Answer {
                status: TIMED_OUT,
                model: String::new(),
                value: None,
                refusal: None,
            })
        }
    }
}

async fn session(base: &str, key: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Session {
        token: String,
    }
    let url = format!("{base}/session");
    let Answer { status, value, .. } =
        post::<Session>(&url, None, &json!({ "serviceKey": key })).await?;
    value
        .map(|s| s.token)
        .ok_or_else(|| unavailable(format!("Nuntius の認証に失敗: {status}")))
}

impl Nuntius {
    pub async fn connect(env: &Env) -> Result<Nuntius> {
        let base = env.var("NUNTIUS_BASE_URL")?.to_string();
        let key = secret(env, "NUNTIUS_SERVICE_KEY")?;
        let token = session(&base, &key).await?;
        Ok(Nuntius {
            base,
            key,
            token,
            limit_logged: false,
        })
    }

    pub async fn chat(
        &mut self,
        system: &str,
        message: &str,
    ) -> std::result::Result<Reply, Failure> {
        let url = format!("{}/chat", self.base);
        let body = json!({
            "model": MODEL,
            "system": system,
            "messages": [{ "role": "user", "content": message }],
            "maxTokens": MAX_TOKENS,
            "effort": "high",
            "stream": false,
        });
        let mut result = post::<Reply>(&url, Some(&self.token), &body).await?;
        if result.status == 401 {
            self.token = session(&self.base, &self.key).await?;
            result = post::<Reply>(&url, Some(&self.token), &body).await?;
        }
        let Answer {
            status,
            model,
            value,
            refusal,
        } = result;
        let Some(mut reply) = value else {
            let limit = refusal.and_then(|r| r.monthly_limit());
            if let Some(message) = &limit
                && !self.limit_logged
            {
                console_error!("{message}");
                self.limit_logged = true;
            }
            return Err(Failure {
                error: unavailable(limit.unwrap_or_else(|| format!("Nuntius が失敗: {status}"))),
                divisible: matches!(status, 400 | 413 | 422 | 500..=599),
            });
        };
        reply.model = model;
        Ok(reply)
    }
}
