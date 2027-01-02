use worker::{Context, Env, Method, Request, Response, ScheduleContext, ScheduledEvent, event};

mod admin;
mod auth;
mod categories;
mod http;
mod jobs;
mod me;
mod nuntius;
mod read;
mod releases;
mod reports;
mod sitemap;
mod write;

use http::{ApiError, Result, percent_decode, problem, response};

async fn throttle(env: &Env, binding: &str, key: String) -> Result<()> {
    if env.rate_limiter(binding)?.limit(key).await?.success {
        Ok(())
    } else {
        Err(ApiError::new(429, "rate_limited", "呼び出しが多すぎます"))
    }
}

async fn public_api(mut req: Request, env: &Env, path: &[&str]) -> Result<Response> {
    let db = env.d1("DB")?;
    let readable = matches!(req.method(), Method::Get | Method::Head);
    let key = write::source_hash(&req, env)?;
    match path {
        ["submissions", batch, "withdraw"] => {
            if req.method() != Method::Post {
                return Err(ApiError::not_allowed("POST"));
            }
            throttle(env, "WRITE_LIMIT", key).await?;
            write::withdraw(&mut req, &db, batch).await
        }
        _ if !readable => Err(ApiError::not_allowed("GET, HEAD")),
        _ => {
            throttle(env, "READ_LIMIT", key).await?;
            match path {
                ["meta"] => read::meta(&req),
                ["tags"] => read::tags(&req, &db).await,
                ["tags", slug, rest @ ..] => {
                    let slug = percent_decode(slug).ok_or_else(ApiError::not_found)?;
                    read::tag(&req, env, &db, &slug, rest).await
                }
                ["words", id] => read::word(&req, &db, id).await,
                ["sources"] => read::sources(&req, &db, None).await,
                ["sources", id] => read::sources(&req, &db, Some(id)).await,
                ["submissions", batch] => write::status(&db, batch).await,
                _ => Err(ApiError::not_found()),
            }
        }
    }
}

fn submissions_open(env: &Env) -> bool {
    env.var("SUBMISSIONS").is_ok_and(|v| v.to_string() == "on")
}

async fn site_api(mut req: Request, env: &Env, path: &[&str]) -> Result<Response> {
    if path == ["auth", "google", "callback"] && req.method() == Method::Get {
        return auth::callback(&req, env).await;
    }
    let db = env.d1("DB")?;
    if let ["admin", rest @ ..] = path {
        throttle(env, "WRITE_LIMIT", write::source_hash(&req, env)?).await?;
        return admin::admin(&mut req, env, &db, rest).await;
    }
    if req.method() == Method::Get {
        match path {
            ["config"] => {
                let list = categories::load(&db).await?.list;
                let categories: Vec<serde_json::Value> = list
                    .iter()
                    .map(|c| {
                        serde_json::json!({
                            "slug": c.slug,
                            "name": c.name,
                            "parent": c.parent.map(|p| &list[p].slug),
                            "aliases": c.aliases.iter().map(|a| &a.slug).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                return http::private_json(
                    200,
                    &serde_json::json!({
                        "turnstile_site_key": env.var("TURNSTILE_SITE_KEY")?.to_string(),
                        "terms_version": write::TERMS_VERSION,
                        "max_batch": write::MAX_BATCH,
                        "submissions_open": submissions_open(env),
                        "next_check_at": write::next_check(&db).await?,
                        "categories": categories,
                    }),
                );
            }
            ["overview"] => {
                throttle(env, "READ_LIMIT", write::source_hash(&req, env)?).await?;
                return read::overview(&req, &db).await;
            }
            ["auth", "google", "start"] => return auth::start(&req, env),
            ["me", rest @ ..] => {
                throttle(env, "READ_LIMIT", write::source_hash(&req, env)?).await?;
                return me::get(&req, &db, rest).await;
            }
            _ => {}
        }
    }
    if req.method() != Method::Post {
        return Err(ApiError::not_found());
    }
    let own = req.url()?.origin().ascii_serialization();
    if req.headers().get("Origin")?.as_deref() != Some(own.as_str()) {
        return Err(ApiError::new(
            403,
            "invalid_request",
            "この画面からだけ送れます",
        ));
    }
    throttle(env, "WRITE_LIMIT", write::source_hash(&req, env)?).await?;
    match path {
        ["submissions"] if submissions_open(env) => write::submit(&mut req, env, &db).await,
        ["submissions"] => Err(ApiError::new(503, "unavailable", "投稿は準備中です")),
        ["reports"] => write::report(&mut req, env, &db).await,
        ["auth", "logout"] => auth::logout(&req, &db).await,
        ["me", "submissions", batch, "withdraw"] => me::withdraw(&mut req, &db, batch).await,
        ["me", "delete"] => me::delete(&req, &db).await,
        _ => Err(ApiError::not_found()),
    }
}

async fn limited_sitemap(req: &Request, env: &Env) -> Result<Response> {
    throttle(env, "READ_LIMIT", write::source_hash(req, env)?).await?;
    sitemap::sitemap(env).await
}

fn serves_files(env: &Env) -> bool {
    env.var("FILES_BASE_URL")
        .is_ok_and(|v| v.to_string().starts_with('/'))
}

async fn file(env: &Env, path: &[&str]) -> Result<Response> {
    let object = env
        .bucket("FILES")?
        .get(path.join("/"))
        .execute()
        .await?
        .ok_or_else(ApiError::not_found)?;
    let bytes = object
        .body()
        .ok_or_else(ApiError::not_found)?
        .bytes()
        .await?;
    response(
        200,
        bytes,
        &[
            ("Content-Type", "application/zip"),
            ("Cache-Control", "public, max-age=31536000, immutable"),
            ("Access-Control-Allow-Origin", "*"),
        ],
    )
}

fn with_cors(response: Response) -> worker::Result<Response> {
    let headers = response.headers().clone();
    headers.set("Access-Control-Allow-Origin", "*")?;
    headers.set(
        "Access-Control-Expose-Headers",
        "ETag, Link, Retry-After, Deprecation, Sunset",
    )?;
    Ok(response.with_headers(headers))
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> worker::Result<Response> {
    let path = req.path();
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let public = segments.starts_with(&["api", "v1"]);
    if public && req.method() == Method::Options {
        let preflight = Response::empty()?.with_status(204);
        preflight
            .headers()
            .set("Access-Control-Allow-Methods", "GET, POST")?;
        preflight.headers().set(
            "Access-Control-Allow-Headers",
            "Authorization, Content-Type, If-None-Match, User-Agent",
        )?;
        return with_cors(preflight);
    }
    let result = match segments.as_slice() {
        ["api", "v1", rest @ ..] => public_api(req, &env, rest).await,
        ["api", "site", rest @ ..] => site_api(req, &env, rest).await,
        ["files", rest @ ..] if serves_files(&env) => file(&env, rest).await,
        ["sitemap.xml"] => limited_sitemap(&req, &env).await,
        _ => Err(ApiError::not_found()),
    };
    let response = match result {
        Ok(response) => response,
        Err(error) => problem(&error)?,
    };
    if public {
        with_cors(response)
    } else {
        Ok(response)
    }
}

#[event(scheduled)]
async fn scheduled(event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    let cron = event.cron();
    let result = if cron == jobs::WEEKLY {
        jobs::cleanup(&env).await
    } else if cron == jobs::REVIEW {
        jobs::review(&env, true).await
    } else {
        releases::releases(&env).await
    };
    if let Err(error) = result {
        worker::console_error!("定期実行に失敗: {}", error.detail);
    }
}
