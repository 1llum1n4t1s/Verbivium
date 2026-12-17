//! ログインの判断のうち、通信に触れない部分。

use serde::Deserialize;

/// Google の ID トークンのうち、確かめる項目。
#[derive(Deserialize)]
pub struct Claims {
    pub iss: String,
    pub aud: String,
    pub exp: i64,
    pub nonce: String,
    pub sub: String,
}

/// 確認をすべて通ったときだけ、利用者 ID を返す。`now` は UNIX 秒。
/// 署名は見ない（トークンの窓口から TLS で直接受け取ったものだけを渡すこと）。
pub fn subject<'a>(claims: &'a Claims, client_id: &str, nonce: &str, now: i64) -> Option<&'a str> {
    let issuer = matches!(
        claims.iss.as_str(),
        "https://accounts.google.com" | "accounts.google.com"
    );
    let sub = claims.sub.as_str();
    (issuer
        && claims.aud == client_id
        && claims.exp > now
        && claims.nonce == nonce
        && (1..=255).contains(&sub.len())
        && sub.is_ascii())
    .then_some(sub)
}

/// ログインの後の戻り先。外へは戻さない。
pub fn return_path(value: &str) -> &'static str {
    if value == "/submit" { "/submit" } else { "/me" }
}

/// 手元の確認用の要求か。
pub fn is_local(scheme: &str, host: &str) -> bool {
    scheme == "http" && matches!(host, "127.0.0.1" | "localhost")
}

/// 偽の Google を使ってよいときだけ、その基点を返す。手元の要求で、値が手元のポートのとき。
pub fn test_base(local: bool, value: Option<&str>) -> Option<&str> {
    value.filter(|value| {
        local
            && value
                .strip_prefix("http://127.0.0.1:")
                .is_some_and(|port| port.parse::<u16>().is_ok())
    })
}

/// 本番は `__Host-` を付ける。手元の http では `Secure` を付けられないので外す。
pub fn cookie_name(name: &str, local: bool) -> String {
    if local {
        name.to_string()
    } else {
        format!("__Host-{name}")
    }
}

/// `Set-Cookie` の値。`max_age` が 0 なら消す。
pub fn set_cookie(name: &str, value: &str, max_age: u32, local: bool) -> String {
    let secure = if local { "" } else { " Secure;" };
    format!(
        "{}={value}; Path=/;{secure} HttpOnly; SameSite=Lax; Max-Age={max_age}",
        cookie_name(name, local)
    )
}

/// `Cookie` ヘッダーから、名前が一致する値を取る。
pub fn cookie_value<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims() -> Claims {
        Claims {
            iss: "https://accounts.google.com".into(),
            aud: "client".into(),
            exp: 100,
            nonce: "nonce".into(),
            sub: "1234567890".into(),
        }
    }

    fn accepted(claims: &Claims) -> bool {
        subject(claims, "client", "nonce", 99).is_some()
    }

    #[test]
    fn claims_are_all_checked() {
        assert_eq!(
            subject(&claims(), "client", "nonce", 99),
            Some("1234567890")
        );
        let broken: [fn(&mut Claims); 8] = [
            |c| c.iss = "https://accounts.example.com".into(),
            |c| c.aud = "other".into(),
            |c| c.exp = 99,
            |c| c.nonce = "other".into(),
            |c| c.sub = String::new(),
            |c| c.sub = "1".repeat(256),
            |c| c.sub = "利用者".into(),
            |c| c.iss = "accounts.google.com.example.com".into(),
        ];
        for (index, change) in broken.iter().enumerate() {
            let mut wrong = claims();
            change(&mut wrong);
            assert!(!accepted(&wrong), "{index}");
        }
        let mut short = claims();
        short.iss = "accounts.google.com".into();
        assert!(accepted(&short));
    }

    #[test]
    fn return_path_stays_on_the_site() {
        assert_eq!(return_path("/submit"), "/submit");
        for value in ["/me", "https://example.com", "//example.com", "/submit/.."] {
            assert_eq!(return_path(value), "/me", "{value}");
        }
    }

    #[test]
    fn test_base_needs_local_request_and_local_port() {
        let fake = "http://127.0.0.1:8796";
        assert_eq!(test_base(true, Some(fake)), Some(fake));
        assert_eq!(test_base(false, Some(fake)), None);
        for value in [
            "https://127.0.0.1:8796",
            "http://example.com",
            "http://127.0.0.1:8796@example.com",
            "http://127.0.0.1.example.com:80",
        ] {
            assert_eq!(test_base(true, Some(value)), None, "{value}");
        }
        assert!(is_local("http", "127.0.0.1") && is_local("http", "localhost"));
        assert!(!is_local("https", "127.0.0.1") && !is_local("http", "verbivium.com"));
    }

    #[test]
    fn cookies_are_host_only_and_secure_outside_local() {
        assert_eq!(
            set_cookie("vb_session", "v", 60, false),
            "__Host-vb_session=v; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=60"
        );
        assert_eq!(
            set_cookie("vb_session", "v", 0, true),
            "vb_session=v; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"
        );
        let header = "a=1; vb_session=abc; b=2";
        assert_eq!(cookie_value(header, "vb_session"), Some("abc"));
        assert_eq!(cookie_value(header, "session"), None);
    }
}
