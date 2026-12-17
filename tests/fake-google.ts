// 手元の確認だけで使う偽の Google。`AUTH_TEST_BASE:http://127.0.0.1:8796` の wrangler dev と組み合わせる。
// 単体で流すと（`bun tests/fake-google.ts`）、画面の確認用に、ログインの画面を開くだけで利用者 ID を返す。

export const CLIENT_ID = "test-client";
export const CLIENT_SECRET = "test-secret";
export const VARS = [
  "--var", `GOOGLE_CLIENT_ID:${CLIENT_ID}`,
  "--var", `GOOGLE_CLIENT_SECRET:${CLIENT_SECRET}`,
  "--var", "AUTH_TEST_BASE:http://127.0.0.1:8796",
];

interface Grant {
  sub: string;
  nonce: string;
  challenge: string;
  redirectUri: string;
  claims?: Record<string, unknown>;
}

export interface LoginOptions {
  returnTo?: string;
  /** ID トークンの項目を差し替えて、確認の失敗を作る。 */
  claims?: Record<string, unknown>;
  /** 認可のときと違う PKCE の値にする。 */
  badChallenge?: boolean;
  /** callback に渡す state を差し替える。 */
  state?: string;
  withoutCookie?: boolean;
  /** 前のセッションの Cookie。 */
  session?: string;
}

const sha256 = (text: string) => new Bun.CryptoHasher("sha256").update(text).digest("base64url");
const b64 = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");

export function startFakeGoogle(browserSub = "browser-user") {
  const codes = new Map<string, Grant>();
  let serial = 0;
  let client = 0;
  const issue = (query: URLSearchParams, sub: string, extra: Partial<Grant> = {}) => {
    const code = `code-${++serial}`;
    codes.set(code, { sub, nonce: query.get("nonce")!, challenge: query.get("code_challenge")!, redirectUri: query.get("redirect_uri")!, ...extra });
    return code;
  };
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 8796,
    async fetch(request) {
      const url = new URL(request.url);
      if (url.pathname === "/o/oauth2/v2/auth") {
        const back = new URL(url.searchParams.get("redirect_uri")!);
        back.searchParams.set("code", issue(url.searchParams, browserSub));
        back.searchParams.set("state", url.searchParams.get("state")!);
        return Response.redirect(back.href, 302);
      }
      if (url.pathname !== "/token" || request.method !== "POST") return new Response("", { status: 404 });
      const form = new URLSearchParams(await request.text());
      const code = form.get("code") ?? "";
      const grant = codes.get(code);
      codes.delete(code); // code は 1 回だけ使える
      const ok =
        grant &&
        form.get("client_id") === CLIENT_ID &&
        form.get("client_secret") === CLIENT_SECRET &&
        form.get("grant_type") === "authorization_code" &&
        form.get("redirect_uri") === grant.redirectUri &&
        sha256(form.get("code_verifier") ?? "") === grant.challenge;
      if (!ok) return Response.json({ error: "invalid_grant" }, { status: 400 });
      const claims = {
        iss: "https://accounts.google.com",
        aud: CLIENT_ID,
        exp: Math.floor(Date.now() / 1000) + 3600,
        nonce: grant.nonce,
        sub: grant.sub,
        ...grant.claims,
      };
      return Response.json({ id_token: `${b64({ alg: "RS256" })}.${b64(claims)}.signature` });
    },
  });

  /** start から callback までを通す。`cookie` は、できたセッションの Cookie（失敗なら空）。 */
  async function login(base: string, sub: string, options: LoginOptions = {}) {
    const start = await fetch(`${base}/api/site/auth/google/start?return=${encodeURIComponent(options.returnTo ?? "/me")}`, { redirect: "manual" });
    const authorize = new URL(start.headers.get("Location")!, base);
    const query = authorize.searchParams;
    const loginCookie = start.headers.getSetCookie()[0]?.split(";")[0] ?? "";
    const code = issue(query, sub, {
      claims: options.claims,
      ...(options.badChallenge ? { challenge: sha256("another-verifier") } : {}),
    });
    const callback = new URL(`${base}/api/site/auth/google/callback`);
    callback.searchParams.set("code", code);
    callback.searchParams.set("state", options.state ?? query.get("state")!);
    const cookies = [options.withoutCookie ? "" : loginCookie, options.session ?? ""].filter(Boolean).join("; ");
    const n = ++client;
    const done = await fetch(callback, {
      redirect: "manual",
      headers: { "CF-Connecting-IP": `198.51.${Math.floor(n / 250)}.${n % 250}`, ...(cookies ? { Cookie: cookies } : {}) },
    });
    const set = done.headers.getSetCookie();
    const session = set.find((value) => value.startsWith("vb_session="))?.split(";")[0] ?? "";
    return { authorize, start, status: done.status, location: done.headers.get("Location"), set, cookie: session };
  }

  return { login, stop: () => server.stop(true) };
}

if (import.meta.main) {
  startFakeGoogle(process.argv[2]);
  console.log("偽の Google を 127.0.0.1:8796 で起動しました");
}
