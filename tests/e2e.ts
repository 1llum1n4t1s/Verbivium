import { $ } from "bun";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { startFakeGoogle } from "./fake-google";

const base = "http://127.0.0.1:8799";
const root = join(import.meta.dir, "..");
const state = process.env.E2E_STATE;
if (!state) throw new Error("E2E_STATE に wrangler dev の --persist-to と同じ置き場を入れる");
const d1 = async (sql: string): Promise<any[]> =>
  JSON.parse(
    await $`${join(root, "node_modules/.bin/wrangler.exe")} d1 execute verbivium --local --persist-to ${state} --json --command ${sql}`.cwd(root).quiet().text(),
  )[0].results;
const google = startFakeGoogle();
const PLACE = encodeURIComponent("地名");
const out = mkdtempSync(join(tmpdir(), "verbivium-e2e-"));
let failures = 0;
const check = (name: string, ok: boolean, detail?: unknown) => {
  if (!ok) failures++;
  console.log(`${ok ? "OK  " : "NG  "}${name}${ok ? "" : " " + JSON.stringify(detail)?.slice(0, 400)}`);
};
const call = async (path: string, init?: RequestInit) => {
  const response = await fetch(base + path, { redirect: "manual", ...init });
  const text = await response.text();
  let body: any = text;
  try {
    body = JSON.parse(text);
  } catch {}
  return { status: response.status, headers: response.headers, body };
};
let client = 0;
const json = (body: unknown, headers: Record<string, string> = {}): RequestInit => ({
  method: "POST",
  headers: { "Content-Type": "application/json", Origin: base, "CF-Connecting-IP": `192.0.2.${++client}`, ...headers },
  body: JSON.stringify(body),
});
const as = (cookie: string): RequestInit => ({ headers: { Cookie: cookie } });
const cron = (expression: string) => call(`/cdn-cgi/handler/scheduled?cron=${encodeURIComponent(expression)}`);
const equal = (a: unknown, b: unknown) => Bun.deepEquals(a, b, true);
const tagUrl = (slug: string) => `/api/v1/tags/${encodeURIComponent(slug)}`;
const surfaces = async (slug: string): Promise<string[]> => (await call(`${tagUrl(slug)}/words?limit=200`)).body.items?.map((w: any) => w.surface).sort();
const NOW = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";
const addCategory = (slug: string, status = "public") =>
  d1(`INSERT INTO tags (slug, name, status, created_at, updated_at) VALUES ('${slug}', '${slug}', '${status}', ${NOW}, ${NOW})`);

for (let i = 0; ; i++) {
  try {
    if ((await fetch(`${base}/api/v1/meta`)).ok) break;
  } catch {}
  if (i > 300) throw new Error("server did not start");
  await Bun.sleep(1000);
}

await cron("*/5 * * * *");
const tags = await call("/api/v1/tags?limit=200");
const place = tags.body.items?.find((t: any) => t.slug === "地名");
check("タグ一覧", tags.status === 200 && place?.latest_version === 1 && place.word_count > 0 && place.parent === null, tags.body);
const seeded = ["ff14", "it", "vtuber", "アニメ", "ゲーム", "スポーツ", "医学", "地名", "音楽", "顔文字", "法律", "漫画", "鉄道", "人名", "日本の地名", "海外の地名", "病名・症状", "医薬品", "検査・治療", "解剖・生理"].sort();
check("移行で入るカテゴリ（別名は一覧に出ない）", equal(tags.body.items.map((t: any) => t.slug).sort(), seeded), tags.body.items.map((t: any) => t.slug));
const config = await call("/api/site/config");
const category = (slug: string, list: any[] = config.body.categories) => list?.find((c: any) => c.slug === slug);
check(
  "config の categories",
  config.body.categories?.length === seeded.length &&
    equal(category("ff14"), { aliases: ["ffxiv"], name: "FF14", parent: "ゲーム", slug: "ff14" }) &&
    equal(category("漫画")?.aliases, ["マンガ"]) &&
    category("ゲーム")?.parent === null &&
    category("vtuber")?.name === "VTuber" &&
    category("vtuber")?.parent === "人名" &&
    category("it")?.name === "IT",
  config.body,
);
const child = await call(tagUrl("ff14"));
check("子のカテゴリの parent", equal(child.body.parent, { slug: "ゲーム", name: "ゲーム" }) && equal(child.body.children, []), child.body);
const parent = await call(tagUrl("ゲーム"));
check("親のカテゴリの children", parent.body.parent === null && equal(parent.body.children, [{ slug: "ff14", name: "FF14" }]), parent.body);
check("一覧の項目の parent", tags.body.items.find((t: any) => t.slug === "ff14")?.parent?.slug === "ゲーム", tags.body.items);
const seededAlias = await call(tagUrl("ffxiv"));
check("移行の別名は転送", seededAlias.status === 308 && seededAlias.headers.get("Location") === tagUrl("ff14"), [seededAlias.status, seededAlias.headers.get("Location")]);

await cron("*/5 * * * *");
check("変更が無ければ版は増えない", (await call(`/api/v1/tags/${PLACE}`)).body.latest_version === 1);
const detail = await call(`/api/v1/tags/${PLACE}`);
check("タグ詳細", detail.body.groups?.open?.word_count > 1000, detail.body);
const etag = detail.headers.get("ETag")!;
check("ETag 304", (await call(`/api/v1/tags/${PLACE}`, { headers: { "If-None-Match": etag } })).status === 304);
const latest = await call(`/api/v1/tags/${PLACE}/releases/latest`);
const head = await fetch(`${base}/api/v1/tags`, { method: "HEAD" });
check("HEAD は本文の無い 200", head.status === 200 && !!head.headers.get("ETag") && (await head.text()) === "", head.status);
const allowOf = async (path: string, method: string) => {
  const response = await fetch(base + path, { method });
  return `${response.status} ${response.headers.get("Allow")}`;
};
const allowed = [await allowOf("/api/v1/tags", "DELETE"), await allowOf("/api/v1/submissions/x/withdraw", "GET")];
check("使えないメソッドは Allow 付きの 405", equal(allowed, ["405 GET, HEAD", "405 POST"]), allowed);
const slashed = await call(`/api/v1/tags/${PLACE}/releases/latest/`);
check("latest の末尾の / は無視する", slashed.status === 302 && slashed.headers.get("Location") === latest.headers.get("Location"), [slashed.status, slashed.headers.get("Location")]);
const preflight = await fetch(`${base}/api/v1/tags`, { method: "OPTIONS", headers: { Origin: "https://example.com", "Access-Control-Request-Method": "GET", "Access-Control-Request-Headers": "user-agent" } });
check("別のサイトから User-Agent を付けて呼べる", !!preflight.headers.get("Access-Control-Allow-Headers")?.toLowerCase().split(", ").includes("user-agent"), preflight.headers.get("Access-Control-Allow-Headers"));
check("latest は 302", latest.status === 302 && latest.headers.get("Location")!.includes("/releases/1?group=open"), [latest.status, latest.headers.get("Location")]);
const release = await call(`/api/v1/tags/${PLACE}/releases/1`);
check("版のファイル 4 形式", release.body.files?.length === 4, release.body);
for (const file of release.body.files ?? []) {
  const bytes = new Uint8Array(await (await fetch(file.url)).arrayBuffer());
  const hash = new Bun.CryptoHasher("sha256").update(bytes).digest("hex");
  check(`sha256 ${file.format}`, hash === file.sha256 && bytes.length === file.bytes, [hash, file]);
  await Bun.write(`${out}/${file.format}.zip`, bytes);
  mkdirSync(`${out}/${file.format}`, { recursive: true });
  await $`tar -xf ${file.format}.zip -C ${file.format}`.cwd(out).quiet();
  const dictionary = ["microsoft-ime", "google", "atok"].includes(file.format) ? `${file.format}.txt` : "words.json";
  const extracted = await Promise.all(["SOURCES.txt", dictionary].map((name) => Bun.file(`${out}/${file.format}/${name}`).exists()));
  check(`ZIP の中身 ${file.format}`, extracted.every(Boolean), [dictionary, extracted]);
}
const words = await call(`/api/v1/tags/${PLACE}/words?limit=2`);
check("語の一覧と続き", words.body.items?.length === 2 && !!words.body.next_cursor, words.body);
const next = await call(`/api/v1/tags/${PLACE}/words?limit=2&cursor=${words.body.next_cursor}`);
const firstPage = words.body.items?.map((w: any) => w.id);
check("続きは別の語", next.status === 200 && next.body.items?.length === 2 && next.body.items.every((w: any) => !firstPage?.includes(w.id)), next.body);
check("空の cursor は最初のページ", (await call(`/api/v1/tags/${PLACE}/words?group=open&cursor=`)).body.items?.length === 50);
check("語の詳細", (await call(`/api/v1/words/${words.body.items?.[0]?.id}`)).body.tags?.[0] === "地名");
check("limit の範囲外は 422", (await call("/api/v1/tags?limit=0")).status === 422);
check("無いタグは 404", (await call("/api/v1/tags/nothing")).status === 404);

const submission = {
  words: [
    { reading: "テストタンゴ", surface: "試験単語", pos: "noun", category_request: "ためし" },
    { reading: "でんわ", surface: "090-1234-5678", pos: "noun", category: "アニメ" },
  ],
  terms_version: config.body.terms_version,
  turnstile_token: "XXXX.DUMMY.TOKEN.XXXX",
};

check("未ログインの状態", (await call("/api/site/me")).body.logged_in === false);
const anonymous = await call("/api/site/submissions", json(submission));
check("未ログインの投稿は 401", anonymous.status === 401 && anonymous.body.code === "login_required", anonymous.body);
check("未ログインの一覧は 401", (await call("/api/site/me/submissions")).status === 401);

const user = await google.login(base, "user-a", { returnTo: "/submit" });
const query = user.authorize.searchParams;
check(
  "認可の要求",
  user.start.status === 302 && query.get("scope") === "openid" && query.get("code_challenge_method") === "S256" && query.get("redirect_uri") === `${base}/api/site/auth/google/callback`,
  user.authorize.href,
);
check("ログイン", user.status === 303 && user.location === "/submit" && !!user.cookie, [user.status, user.location, user.set]);
check(
  "Cookie は 2 本",
  user.set.length === 2 && user.set[0]!.includes("HttpOnly; SameSite=Lax; Max-Age=2592000") && user.set[1]!.startsWith("vb_login=;") && user.set[1]!.includes("Max-Age=0"),
  user.set,
);
const me = await call("/api/site/me", as(user.cookie));
check("ログイン中の状態", me.body.logged_in === true && !!me.body.created_at && /^[0-9a-f]{64}$/.test(me.body.user_key) && Object.keys(me.body).length === 3, me.body);
const account = (await d1("SELECT id, google_sub FROM users"))[0];
check("利用者の識別子は内部の ID と sub を出さない", !me.body.user_key.includes(account.id) && !me.body.user_key.includes(account.google_sub), [me.body.user_key, account]);

check("他の Origin は 403", (await call("/api/site/submissions", json(submission, { Origin: "https://example.com", Cookie: user.cookie }))).status === 403);
const sent = await call("/api/site/submissions", json(submission, { Cookie: user.cookie }));
check("投稿", sent.status === 201 && sent.body.queued === 1 && sent.body.rejected?.[0]?.code === "personal_info" && !("withdraw_token" in sent.body), sent.body);
const batch = sent.body.batch_id;
const listed = await call("/api/site/me/submissions", as(user.cookie));
check("自分の一覧", listed.body.items?.[0]?.batch_id === batch && listed.body.items[0].total === 2 && listed.body.items[0].queued === 1 && listed.body.items[0].rejected === 1, listed.body);
const own = await call(`/api/site/me/submissions/${batch}`, as(user.cookie));
const requested = own.body.items?.[0];
check(
  "自分の受付の内容（カテゴリは決定待ち）",
  requested?.surface === "試験単語" && requested.reading === "てすとたんご" && requested.pos === "noun" && equal(requested.tags, []) && requested.category_request === "ためし",
  own.body,
);

const other = await google.login(base, "user-b");
check("利用者ごとに識別子が違う", (await call("/api/site/me", as(other.cookie))).body.user_key !== me.body.user_key);
check("他人の受付は 404", (await call(`/api/site/me/submissions/${batch}`, as(other.cookie))).status === 404);
check("他人は取り下げられない", (await call(`/api/site/me/submissions/${batch}/withdraw`, json({}, { Cookie: other.cookie }))).status === 404);
check("他人の一覧は空", (await call("/api/site/me/submissions", as(other.cookie))).body.items?.length === 0);
for (const key of ["", "account"]) {
  const denied = await call(`/api/v1/submissions/${batch}/withdraw`, json({}, { Authorization: `Bearer ${key}` }));
  check(`公開 API の鍵では 401（${key || "空"}）`, denied.status === 401 && denied.body.code === "invalid_token", denied.body);
}
check("検査待ち", (await call(`/api/v1/submissions/${batch}`)).body.items?.[0]?.status === "queued");

const sorter = await google.login(base, "user-category");
const send = (list: object[], cookie = sorter.cookie) =>
  call("/api/site/submissions", json({ ...submission, words: list.map((word, i) => ({ reading: "かてごり", surface: `分類${i}`, pos: "noun", ...word })) }, { Cookie: cookie }));
const refusals: [object, string][] = [
  [{ category: "存在しない" }, "invalid_category"],
  [{ category: "" }, "invalid_category"],
  [{}, "invalid_category"],
  [{ category: "ゲーム", category_request: "両方" }, "invalid_category"],
  [{ category: "ゲーム", category_request: "" }, "invalid_category"],
  [{ category_request: "その他" }, "invalid_category"],
  [{ category_request: "Ｍｉｓｃ" }, "invalid_category"],
  [{ category_request: "空 白" }, "invalid_category"],
  [{ category_request: "あ".repeat(21) }, "invalid_category"],
  [{ category_request: "me@example.com" }, "personal_info"],
  [{ tags: ["ゲーム"] }, "invalid_category"],
];
const invalid = await send(refusals.map(([word]) => word));
check(
  "使えないカテゴリの指定",
  invalid.status === 201 && invalid.body.queued === 0 && equal(invalid.body.rejected?.map((r: any) => r.code), refusals.map(([, code]) => code)),
  invalid.body,
);
const emptiedRows = await d1(`SELECT COUNT(*) AS n FROM submissions WHERE batch_id = '${invalid.body.batch_id}' AND surface = '' AND tags = '[]' AND category_request IS NULL`);
check("断った語は内容を残さない", emptiedRows[0].n === refusals.length, emptiedRows);
const matched = await send([{ category_request: "ＦＦＸＩＶ" }, { category_request: "まんが" }, { category_request: "#ゲーム" }, { category: "FFXIV" }, { category: null, category_request: "あ".repeat(20) }]);
const matchedRows = await d1(`SELECT tags, category_request FROM submissions WHERE batch_id = '${matched.body.batch_id}' ORDER BY idx`);
check(
  "希望の名前が今あるカテゴリや別名と同じなら、そのまま入れる",
  equal(matchedRows.map((r) => [r.tags, r.category_request]), [['["ff14"]', null], ['["漫画"]', null], ['["ゲーム"]', null], ['["ff14"]', null], ["[]", "あ".repeat(20)]]),
  matchedRows,
);
await call(`/api/site/me/submissions/${matched.body.batch_id}/withdraw`, json({}, { Cookie: sorter.cookie }));

const admin = { Authorization: "Bearer local-development-only-admin-token-0001" };
const review = () => call("/api/site/admin/review", json({}, admin));
const pendingList = () => call("/api/site/admin/pending", { headers: admin });
check("管理は鍵が要る", (await call("/api/site/admin/pending")).status === 401);
check("カテゴリ決定待ちの一覧", equal((await pendingList()).body.requests, [{ name: "ためし", queued: 1, held: 0 }]), (await pendingList()).body);
check("検査の前はカテゴリが無い", (await call(tagUrl("ためし"))).status === 404);

await d1("CREATE TRIGGER fail_assign BEFORE UPDATE OF tags ON submissions BEGIN SELECT RAISE(ABORT, 'test'); END");
const failed = await review();
await d1("DROP TRIGGER fail_assign");
const untouchedRequest = await d1(`SELECT status, tags, category_request, check_result, (SELECT COUNT(*) FROM tags WHERE slug = 'ためし') AS made FROM submissions WHERE batch_id = '${batch}' AND idx = 0`);
check("カテゴリを作る途中の失敗は何も残さない", failed.status === 500 && equal(untouchedRequest, [{ status: "queued", tags: "[]", category_request: "ためし", check_result: null, made: 0 }]), [failed.status, untouchedRequest]);

const reviewed = await review();
check("検査", reviewed.status === 200, reviewed.body);
const results = () =>
  Promise.all([
    d1("SELECT id, slug, parent_id, created_by, alias_of, status, dirty FROM tags ORDER BY id"),
    d1("SELECT word_id, tag_id, source_id, removed_at FROM word_tags WHERE source_id = 1 ORDER BY word_id, tag_id"),
    d1("SELECT id, status, tags, category_request, check_result FROM submissions ORDER BY id"),
  ]);
const once = await results();
await review();
check("検査を繰り返しても変わらない", equal(await results(), once), await results());
const accepted = await call(`/api/v1/submissions/${batch}`);
check("受け入れ", accepted.body.items?.[0]?.status === "accepted" && !!accepted.body.items[0].word_id, accepted.body);
const made = await d1("SELECT created_by, parent_id, status, name FROM tags WHERE slug = 'ためし'");
check("希望の名前から新しいカテゴリができる", equal(made, [{ created_by: "ai", parent_id: null, status: "public", name: "ためし" }]), made);
check("新しいカテゴリは選択肢に出る", !!category("ためし", (await call("/api/site/config")).body.categories));
check("決まった語は決定待ちに出ない", equal((await pendingList()).body.requests, []));
const decided = (await call(`/api/site/me/submissions/${batch}`, as(user.cookie))).body.items?.[0];
check("決まった後も希望の名前は残る", equal(decided?.tags, ["ためし"]) && decided.category_request === "ためし", decided);
check("承認の操作は無い", (await call(`/api/site/admin/tags/${encodeURIComponent("ためし")}/approve`, json({}, admin))).status === 404);
await cron("*/5 * * * *");
const published = await call(tagUrl("ためし"));
check("版ができる", published.body.groups?.open?.word_count === 1, published.body);
const after = await call(`/api/v1/submissions/${batch}`);
check("公開された版が分かる", after.body.items?.[0]?.published?.version === 1, after.body);

const none = await call(`/api/site/me/submissions/${batch}/withdraw`, json({ items: [] }, { Cookie: user.cookie }));
check("番号が空なら取り下げない", none.body.items?.[0]?.status === "accepted", none.body);
const gone = await call(`/api/site/me/submissions/${batch}/withdraw`, json({ items: [0] }, { Cookie: user.cookie }));
check("本人の取り下げ", gone.body.items?.[0]?.status === "withdrawn" && gone.body.items[0].surface === "" && gone.body.items[0].category_request === null, gone.body);
const again = await call(`/api/site/me/submissions/${batch}/withdraw`, json({}, { Cookie: user.cookie }));
check("2 回目の取り下げも同じ結果", again.body.items?.[0]?.status === "withdrawn", again.body);
await cron("*/5 * * * *");
const emptied = await call(tagUrl("ためし"));
check("取り下げ後の版は空", emptied.body.latest_version === 2 && !emptied.body.groups?.open, emptied.body);

const wordId = words.body.items?.[0]?.id;
const DUMMY_TOKEN = "XXXX.DUMMY.TOKEN.XXXX";
const report = (word: string | number, body: object, ip = "203.0.113.1") => call("/api/site/reports", json({ word_id: String(word), turnstile_token: DUMMY_TOKEN, ...body }, { "CF-Connecting-IP": ip }));
const reported = await report(wordId, { kind: "reading" });
check("指摘", reported.status === 201, reported.body);
const repeated = await report(wordId, { kind: "reading" });
check("同じ指摘の繰り返し", repeated.status === 201, repeated.body);
const openReports = (await pendingList()).body.reports;
check(
  "指摘は管理の一覧に 1 件で、検査待ちのまま残る",
  openReports?.length === 1 && String(openReports[0].word_id) === wordId && openReports[0].kind === "reading" && openReports[0].tag === null && openReports[0].status === "open" &&
    openReports[0].check_result === null && openReports[0].hidden === false && openReports[0].reason === "" && !!openReports[0].reading && !!openReports[0].surface && !!openReports[0].pos,
  openReports,
);
check("AI が処理した一覧は空", equal((await pendingList()).body.actions, []), (await pendingList()).body);

const pages = ["/", `/tags/${PLACE}`, "/submit", "/me"].map((path) => [path, "text/html", true] as const);
const assets = ([["/google-g.svg", "image/svg+xml", true], ["/main.js", "text/javascript", false], ["/parser.wasm", "application/wasm", false], ["/style.css", "text/css", false], ["/fonts.css", "text/css", false]] as const);
for (const [path, type, untouched] of [...pages, ...assets]) {
  const response = await fetch(base + path, { headers: { "Sec-Fetch-Mode": "navigate" } });
  const cache = response.headers.get("Cache-Control") ?? "";
  check(
    `画面 ${path}`,
    response.status === 200 && !!response.headers.get("Content-Security-Policy") && !!response.headers.get("Content-Type")?.startsWith(type) && cache.includes("must-revalidate") && cache.includes("no-transform") === untouched,
    [response.status, response.headers.get("Content-Type"), cache],
  );
}
const same = { ...submission, words: [{ reading: "カサナリ", surface: "重複語", pos: "noun", category: "スポーツ" }] };
const first = await call("/api/site/submissions", json(same, { Cookie: user.cookie }));
await review();
const second = await call("/api/site/submissions", json(same, { Cookie: user.cookie }));
await review();
const dup = await call(`/api/v1/submissions/${second.body.batch_id}`);
check("重複も受け入れる", dup.body.items?.[0]?.status === "accepted" && dup.body.items[0].code === "duplicate", dup.body);
await cron("*/5 * * * *");
await call(`/api/site/me/submissions/${first.body.batch_id}/withdraw`, json({}, { Cookie: user.cookie }));
await cron("*/5 * * * *");
const kept = await call(tagUrl("スポーツ"));
check("他の投稿が残る語は消えない", kept.body.groups?.open?.word_count === 1, kept.body);

const many = (count: number) => ({
  ...submission,
  words: Array.from({ length: count }, (_, i) => ({ reading: "たいりょう", surface: `大量${i}`, pos: "noun", category: "音楽" })),
});
const bulk = await call("/api/site/submissions", json(many(1500), { Cookie: user.cookie }));
check("1,000 語超の投稿", bulk.status === 201 && bulk.body.queued === 1500, bulk.body);
const bulkItems = (await call(`/api/site/me/submissions/${bulk.body.batch_id}`, as(user.cookie))).body.items;
check("1,000 語超の受付は 1 件", bulkItems?.length === 1500 && bulkItems[1499].index === 1499 && bulkItems[1499].surface === "大量1499", bulkItems?.length);
const excess = await call("/api/site/submissions", json(many(50_001), { Cookie: user.cookie }));
check("50,000 語超は拒否", excess.status === 422 && excess.body.detail?.includes("50000"), [excess.status, excess.body]);
check("拒否した語は残らない", (await d1("SELECT COUNT(*) AS n FROM submissions WHERE surface = '大量50000'"))[0].n === 0);
const uploader = (await d1(`SELECT user_id AS id FROM submissions WHERE batch_id = '${bulk.body.batch_id}' LIMIT 1`))[0].id;
const today = (await d1(`SELECT COUNT(*) AS n FROM submissions WHERE user_id = '${uploader}' AND created_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 day')`))[0].n;
await d1(`INSERT INTO submissions (batch_id, idx, withdraw_token_hash, reading, surface, pos, tags, terms_version, status, via, created_at, user_id) WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ${99_999 - today}) SELECT 'filler', i, 'account', 'う', 'め', 'noun', '[]', 'x', 'withdrawn', '', strftime('%Y-%m-%dT%H:%M:%SZ','now'), '${uploader}' FROM n`);
const over = await call("/api/site/submissions", json(many(2), { Cookie: user.cookie }));
check("1 日の上限を超える投稿は拒否", over.status === 429, [over.status, over.body]);
check("上限で断った語は残らない", (await d1(`SELECT COUNT(*) AS n FROM submissions WHERE user_id = '${uploader}' AND created_at > strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 day')`))[0].n === 99_999);
await d1("DELETE FROM submissions WHERE batch_id = 'filler'");
const emptiedBulk = await call(`/api/site/me/submissions/${bulk.body.batch_id}/withdraw`, json({}, { Cookie: user.cookie }));
check("1,000 語超の取り下げ", emptiedBulk.body.items?.every((item: { status: string }) => item.status === "withdrawn"), emptiedBulk.status);

const another = await google.login(base, "user-a", { session: other.cookie });
check("再ログインで前のセッションは消える", (await call("/api/site/me", as(other.cookie))).body.logged_in === false);
check("再ログインしても識別子は同じ", (await call("/api/site/me", as(another.cookie))).body.user_key === me.body.user_key);
const out1 = await call("/api/site/auth/logout", json({}, { Cookie: another.cookie }));
check("ログアウト", out1.status === 204 && out1.headers.getSetCookie()[0]!.includes("Max-Age=0"), [out1.status, out1.headers.getSetCookie()]);
check("ログアウト後は無効", (await call("/api/site/me/submissions", as(another.cookie))).status === 401);
const removed = await call("/api/site/me/delete", json({}, { Cookie: user.cookie }));
check("アカウントの削除", removed.status === 204, [removed.status, removed.body]);
check("削除後は無効", (await call("/api/site/submissions", json(same, { Cookie: user.cookie }))).status === 401);
const orphan = await d1(`SELECT COUNT(*) AS n, COUNT(user_id) AS owned FROM submissions WHERE batch_id = '${second.body.batch_id}'`);
check("削除後は user_id が空", orphan[0].n === 1 && orphan[0].owned === 0, orphan);
check("削除後も公開の状態は残る", (await call(`/api/v1/submissions/${second.body.batch_id}`)).body.items?.[0]?.status === "accepted");
check("削除後も公開した語は残る", (await surfaces("スポーツ"))[0] === "重複語");
check(
  "削除後の受付は鍵で取り下げられない",
  (await call(`/api/v1/submissions/${second.body.batch_id}/withdraw`, json({}, { Authorization: "Bearer account" }))).status === 401,
);
const reborn = await google.login(base, "user-a");
const fresh = await call("/api/site/me/submissions", as(reborn.cookie));
check("再ログインは空の新しいアカウント", fresh.status === 200 && fresh.body.items?.length === 0, fresh.body);
check("作り直したアカウントは識別子が変わる", (await call("/api/site/me", as(reborn.cookie))).body.user_key !== me.body.user_key);

const owner = (await d1("SELECT id FROM users WHERE google_sub = 'user-a'"))[0].id;
await d1(
  `WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 101) INSERT INTO submissions (batch_id, idx, source_hash, withdraw_token_hash, reading, surface, pos, tags, terms_version, status, created_at, user_id) SELECT printf('%032x', i), 0, 'x', 'account', 'よみ', '語' || i, 'noun', '[]', 't', 'queued', '2026-12-17T00:00:00Z', '${owner}' FROM n`,
);
const oldest = "1".padStart(32, "0");
const page1 = await call("/api/site/me/submissions", as(reborn.cookie));
check("一覧は 100 件ずつ", page1.body.items?.length === 100 && !!page1.body.next, [page1.body.items?.length, page1.body.next]);
const rest = () => call(`/api/site/me/submissions?before=${page1.body.next}`, as(reborn.cookie));
const page2 = await rest();
check("続きで一番古い受付に届く", page2.body.items?.length === 1 && page2.body.items[0].batch_id === oldest && page2.body.next === null, page2.body);
await call(`/api/site/me/submissions/${oldest}/withdraw`, json({}, { Cookie: reborn.cookie }));
check("古い受付を取り下げた後も続きに出る", (await rest()).body.items?.[0]?.withdrawn === 1);
check("壊れた続きの指定は 422", (await call("/api/site/me/submissions?before=%21", as(reborn.cookie))).status === 422);

const racer = await google.login(base, "user-race");
const bytes = new TextEncoder().encode(JSON.stringify({ ...submission, words: [{ reading: "ショウメツ", surface: "削除中の語", pos: "noun", category: "アニメ" }] }));
let resume = () => {};
const held = new Promise<void>((resolve) => (resume = resolve));
const slow = new ReadableStream({
  async start(controller) {
    controller.enqueue(bytes.slice(0, 10));
    await held;
    controller.enqueue(bytes.slice(10));
    controller.close();
  },
});
const pending = call("/api/site/submissions", { ...json({}, { Cookie: racer.cookie }), body: slow });
await Bun.sleep(3000);
check("送信中のアカウント削除", (await call("/api/site/me/delete", json({}, { Cookie: racer.cookie }))).status === 204);
resume();
const late = await pending;
check("消えた利用者の投稿は 401", late.status === 401 && late.body.code === "login_required", late.body);
check("消えた利用者の投稿は残らない", (await d1("SELECT COUNT(*) AS n FROM submissions WHERE surface = '削除中の語'"))[0].n === 0);

await d1("ALTER TABLE sessions RENAME TO sessions_off");
const noDb = await google.login(base, "user-c", { returnTo: "/submit" });
await d1("ALTER TABLE sessions_off RENAME TO sessions");
check("D1 の失敗はログイン失敗の画面へ", noDb.status === 303 && noDb.location === "/submit?login=failed" && !noDb.cookie, [noDb.status, noDb.location]);
const bursts: string[] = [];
for (let i = 0; i < 30; i++) {
  const result = await call("/api/site/auth/google/callback?error=x", { headers: { Cookie: "vb_login=s.v.n.s", "CF-Connecting-IP": "203.0.113.9" } });
  bursts.push(`${result.status} ${result.headers.get("Location")}`);
}
check("回数の制限もログイン失敗の画面へ", bursts.every((line) => line.startsWith("303 /submit?login=")) && bursts.includes("303 /submit?login=failed"), bursts);

const sessions = async () => (await d1("SELECT COUNT(*) AS n FROM sessions"))[0].n;
const before = await sessions();
const refused: [string, Parameters<typeof google.login>[2], string][] = [
  ["state が違う", { state: "wrong" }, "/me?login=failed"],
  ["Cookie が無い", { withoutCookie: true }, "/me?login=expired"],
  ["aud が違う", { claims: { aud: "someone" } }, "/me?login=failed"],
  ["iss が違う", { claims: { iss: "https://example.com" } }, "/me?login=failed"],
  ["nonce が違う", { claims: { nonce: "wrong" } }, "/me?login=failed"],
  ["期限切れ", { claims: { exp: 1 } }, "/me?login=failed"],
  ["PKCE が違う", { badChallenge: true, returnTo: "/submit" }, "/submit?login=failed"],
];
for (const [name, options, location] of refused) {
  const result = await google.login(base, "user-c", options);
  check(`${name}ログインは失敗`, result.status === 303 && result.location === location && !result.cookie, [result.status, result.location, result.set]);
}
check("失敗ではセッションが増えない", (await sessions()) === before, [before, await sessions()]);
const cancelled = await call("/api/site/auth/google/callback?error=access_denied&state=x", as("vb_login=s1.v1.n1.s"));
check("取りやめ", cancelled.status === 303 && cancelled.headers.get("Location") === "/submit?login=cancelled", [cancelled.status, cancelled.headers.get("Location")]);
const outside = await google.login(base, "user-c", { returnTo: "https://example.com" });
check("外への戻り先は /me", outside.location === "/me", outside.location);

const key = "anonymous-withdraw-key";
const keyHash = new Bun.CryptoHasher("sha256").update(key).digest("hex");
const old = "0123456789abcdef0123456789abcdef";
await d1(
  `INSERT INTO submissions (batch_id, idx, source_hash, withdraw_token_hash, reading, surface, pos, tags, terms_version, status, created_at) VALUES ('${old}', 0, 'x', '${keyHash}', 'トクメイ', '匿名語', 'noun', json_array('アニメ'), '2026-12-17', 'queued', '2026-12-17T00:00:00Z')`,
);
check("匿名の登録は違う鍵なら 401", (await call(`/api/v1/submissions/${old}/withdraw`, json({}, { Authorization: "Bearer wrong" }))).status === 401);
const legacy = await call(`/api/v1/submissions/${old}/withdraw`, json({}, { Authorization: `Bearer ${key}` }));
check("匿名の登録は鍵で取り下げられる", legacy.body.items?.[0]?.status === "withdrawn", legacy.body);

const tagger = await google.login(base, "user-tags");
const register = async (list: [string, string, string][]) => {
  const result = await call("/api/site/submissions", json({ ...submission, words: list.map(([reading, surface, slug]) => ({ reading, surface, pos: "noun", category: slug })) }, { Cookie: tagger.cookie }));
  await review();
  return result.body.batch_id as string;
};
const releaseAll = async () => {
  for (let i = 0; i < 6; i++) await cron("*/5 * * * *");
};
const found = async (query: string): Promise<string[]> => (await call(`/api/v1/tags?${query}`)).body.items?.map((t: any) => t.slug);
const withdrawAll = (batch: string, items?: number[]) => call(`/api/site/me/submissions/${batch}/withdraw`, json(items ? { items } : {}, { Cookie: tagger.cookie }));
const liveRows = async (surface: string) => (await d1(`SELECT t.slug FROM word_tags wt JOIN words w ON w.id = wt.word_id JOIN tags t ON t.id = wt.tag_id WHERE w.surface = '${surface}' AND wt.removed_at IS NULL ORDER BY t.slug`)).map((r) => r.slug);

const batchA = await register([["えおるぜあ", "エオルゼア", "ff14"], ["みこって", "ミコッテ", "ff14"]]);
const batchB = await register([["えおるぜあ", "エオルゼア", "ffxiv"], ["あうら", "アウラ", "ffxiv"]]);
const batchC = await register([["げーむき", "ゲーム機", "ゲーム"], ["どっとえ", "ドット絵", "ゲーム"], ["こんとろーら", "コントローラー", "ゲーム"], ["かせっと", "カセット", "ゲーム"]]);
await releaseAll();
check("別名の指定は正規のカテゴリに入る", equal((await call(`/api/site/me/submissions/${batchB}`, as(tagger.cookie))).body.items?.map((i: any) => i.tags), [["ff14"], ["ff14"]]));
check("子のカテゴリの語", equal(await surfaces("ff14"), ["アウラ", "エオルゼア", "ミコッテ"]), await surfaces("ff14"));
check("子に入れた語は親にも入る", equal(await surfaces("ゲーム"), ["アウラ", "エオルゼア", "カセット", "ゲーム機", "コントローラー", "ドット絵", "ミコッテ"].sort()), await surfaces("ゲーム"));
check("子の語は親の版にも入る", (await call(tagUrl("ゲーム"))).body.groups?.open?.word_count === 7 && (await call(tagUrl("ff14"))).body.groups?.open?.word_count === 3);
const publishedB = (await call(`/api/v1/submissions/${batchB}`)).body.items;
check("子に投稿した語の公開版は子の版", publishedB?.[0]?.code === "duplicate" && publishedB[1].published?.tag === "ff14", publishedB);
const miqo = (await call(`/api/v1/submissions/${batchA}`)).body.items?.[1]?.word_id;
check("子の語のカテゴリは子と親", equal((await call(`/api/v1/words/${miqo}`)).body.tags, ["ff14", "ゲーム"]));

for (const [query, expected] of [
  ["FF", ["ff14"]],
  ["ＦＦ１４", ["ff14"]],
  ["ffxiv", ["ff14"]],
  ["げーむ", ["ゲーム"]],
  ["ｹﾞｰﾑ", ["ゲーム"]],
  ["#ff14", ["ff14"]],
  ["＃ｆｆ", ["ff14"]],
  ["まんが", ["漫画"]],
  ["チメイ", []],
] as const) {
  const hit = await found(`q=${encodeURIComponent(query)}`);
  check(`タグ検索 ${query}`, equal(hit, expected), hit);
}
const unfiltered = await found("q=%23");
check("# だけは絞らない", unfiltered?.length > 0 && equal(unfiltered, await found("")), unfiltered);

const ranked: any[] = (await call("/api/v1/tags?sort=words&limit=200")).body.items;
check(
  "語数順",
  ranked[0]?.word_count > 0 && ranked.slice(1).every((t, i) => ranked[i].word_count > t.word_count || (ranked[i].word_count === t.word_count && ranked[i].slug < t.slug)),
  ranked.map((t) => [t.slug, t.word_count]),
);
const walked: string[] = [];
for (let cursor: string | null = ""; cursor !== null && walked.length <= ranked.length; ) {
  const page: any = (await call(`/api/v1/tags?sort=words&limit=1&cursor=${cursor}`)).body;
  walked.push(...page.items.map((t: any) => t.slug));
  cursor = page.next_cursor;
}
check("語数順の続き", equal(walked, ranked.map((t) => t.slug)), walked);
const gamesRanked = await found(`sort=words&q=${encodeURIComponent("げーむ")}`);
check("語数順と検索", equal(gamesRanked, ["ゲーム"]), gamesRanked);
const children = await found(`sort=words&parent=${encodeURIComponent("ゲーム")}`);
check("parent で子だけを返す", equal(children, ["ff14"]), children);
check("parent と q の両方で絞る", equal(await found(`parent=${encodeURIComponent("ゲーム")}&q=zzz`), []));
check("知らない parent は空", equal(await found("parent=zzz"), []));
const top: any = (await call("/api/site/overview")).body;
const gameTop = top.items.find((t: any) => t.slug === "ゲーム");
check("一覧は最上位だけで、子を添える", gameTop?.child_count === 1 && gameTop.children[0]?.slug === "ff14" && !top.items.some((t: any) => t.slug === "ff14"), top);
check("公開中の辞書の数は 0 語を除く", top.count === ranked.filter((t) => t.word_count > 0).length, top.count);
const slugCursor = (await call("/api/v1/tags?limit=1")).body.next_cursor;
check("sort 無しの cursor は語数順に使えない", (await call(`/api/v1/tags?sort=words&cursor=${slugCursor}`)).status === 422);
check("知らない sort は 422", (await call("/api/v1/tags?sort=name")).status === 422);

const places = `${tagUrl("地名")}/words`;
const list: any[] = (await call(`${places}?limit=200`)).body.items;
const jumped = (await call(`${places}?offset=150&limit=2`)).body;
check("番号で飛ぶ", equal(jumped.items, list.slice(150, 152)), jumped);
const following = (await call(`${places}?limit=2&cursor=${jumped.next_cursor}`)).body;
check("飛んだ先からの続き", equal(following.items, list.slice(152, 154)), following);
const beyond = (await call(`${places}?offset=1000000`)).body;
check("末尾より先は空", beyond.items?.length === 0 && beyond.next_cursor === null, beyond);
for (const query of ["offset=-1", "offset=a", "offset=10000001", `offset=1&cursor=${jumped.next_cursor}`, `q=${"a".repeat(51)}`]) {
  check(`語の一覧の誤り ${query.slice(0, 20)}`, (await call(`${places}?${query}`)).status === 422);
}
const target = list[3];
const katakana = [...target.reading].map((c) => (c >= "ぁ" && c <= "ゖ" ? String.fromCharCode(c.charCodeAt(0) + 0x60) : c)).join("");
for (const [name, query] of [["表記", target.surface], ["読み", target.reading], ["カタカナの読み", katakana]]) {
  const items: any[] = (await call(`${places}?limit=200&q=${encodeURIComponent(query)}`)).body.items;
  check(`語の検索（${name}）`, items.some((w) => w.id === target.id) && items.every((w) => w.surface.includes(query) || w.reading.includes(target.reading)), [query, items.slice(0, 3)]);
}
const towns: any[] = (await call(`${places}?limit=3&q=${encodeURIComponent("町")}`)).body.items;
const secondTown = (await call(`${places}?limit=1&offset=1&q=${encodeURIComponent("町")}`)).body.items;
check("検索の中で番号を数える", towns.length === 3 && secondTown?.[0]?.id === towns[1].id, [towns, secondTown]);
const narrow = (await call(`${tagUrl("ゲーム")}/words?q=${encodeURIComponent("ﾄﾞｯﾄ")}`)).body.items;
check("半角の検索語", narrow?.length === 1 && narrow[0].surface === "ドット絵", narrow);
check("一致しない検索語", (await call(`${places}?q=zzzz`)).body.items?.length === 0);

const nextAt = (await call("/api/site/config")).body.next_check_at;
check("送る前に次の検査日が分かる", /^\d{4}-\d{2}-\d{2}T00:00:00Z$/.test(nextAt), nextAt);

const mine = async () => (await call("/api/site/me/submissions", as(tagger.cookie))).body.items as any[];
const batchOf = async (id: string) => (await mine()).find((b) => b.batch_id === id);
check("受付のカテゴリと先頭の語", equal((await batchOf(batchA))?.words, ["エオルゼア", "ミコッテ"]) && equal((await batchOf(batchA))?.tags, ["ff14"]), await batchOf(batchA));
check("先頭の語は 3 つまで", equal((await batchOf(batchC))?.words, ["ゲーム機", "ドット絵", "コントローラー"]), await batchOf(batchC));
await withdrawAll(batchC, [0]);
check("取り下げた語は先頭の語に出ない", equal((await batchOf(batchC))?.words, ["ドット絵", "コントローラー", "カセット"]), await batchOf(batchC));

const batchE = await register([["みこって", "ミコッテ", "ゲーム"]]);
await withdrawAll(batchA);
await withdrawAll(batchA);
check("取り下げても他の投稿がある語は残る", equal(await liveRows("エオルゼア"), ["ff14", "ゲーム"]), await liveRows("エオルゼア"));
check("親への投稿が残る語は子からだけ消える", equal(await liveRows("ミコッテ"), ["ゲーム"]), await liveRows("ミコッテ"));
await withdrawAll(batchB);
check(
  "子の投稿の取り下げは子と親の両方から消える",
  equal(await liveRows("エオルゼア"), []) && equal(await liveRows("アウラ"), []) && equal(await surfaces("ff14"), []) && !(await surfaces("ゲーム")).includes("アウラ"),
  [await surfaces("ff14"), await surfaces("ゲーム")],
);
await withdrawAll(batchE);
const miqoAfter = (await call(`/api/v1/words/${miqo}`)).body;
check("取り下げた語は元の行も残らない", equal(await liveRows("ミコッテ"), []) && miqoAfter.removed === "removed", miqoAfter);

const taggerId = (await d1("SELECT id FROM users WHERE google_sub = 'user-tags'"))[0].id;
const legacyBatch = "f".repeat(32);
await d1(
  `INSERT INTO submissions (batch_id, idx, source_hash, withdraw_token_hash, reading, surface, pos, tags, terms_version, status, created_at, user_id) VALUES ('${legacyBatch}', 0, 'x', 'account', 'ふるいかたち', '旧形式の語', 'noun', json_array('ff14','ffxiv','ゲーム'), '2026-12-17.2', 'queued', ${NOW}, '${taggerId}'), ('${legacyBatch}', 1, 'x', 'account', 'じゆうにゅうりょく', '自由入力の語', 'noun', json_array('自由入力'), '2026-12-17.2', 'queued', ${NOW}, '${taggerId}')`,
);
await review();
const legacyStatus = async () => (await call(`/api/v1/submissions/${legacyBatch}`)).body.items?.map((i: any) => i.status);
check("旧形式の投稿は受け入れ、公開していないカテゴリの語は待ちのまま", equal(await legacyStatus(), ["accepted", "queued"]), await legacyStatus());
check("旧形式の語は子と親に 1 行ずつ", equal(await liveRows("旧形式の語"), ["ff14", "ゲーム"]), await liveRows("旧形式の語"));
await withdrawAll(legacyBatch);
check("旧形式の投稿の取り下げ", equal(await liveRows("旧形式の語"), []) && equal(await legacyStatus(), ["withdrawn", "withdrawn"]), await liveRows("旧形式の語"));
await releaseAll();
check("版の語数は現在の語と同じ", (await call(tagUrl("ゲーム"))).body.groups?.open?.word_count === (await surfaces("ゲーム")).length);

await d1(`INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at) SELECT 'ドラクエ', 'ドラクエ', 'public', id, ${NOW}, ${NOW} FROM tags WHERE slug = 'ゲーム' AND parent_id IS NULL AND alias_of IS NULL AND status = 'public'`);
await d1(`INSERT INTO tags (slug, name, status, alias_of, created_at, updated_at) SELECT 'dq', 'DQ', 'public', id, ${NOW}, ${NOW} FROM tags WHERE slug = 'ドラクエ' AND alias_of IS NULL`);
const handmade = category("ドラクエ", (await call("/api/site/config")).body.categories);
check("手で足した子と別名", handmade?.parent === "ゲーム" && equal(handmade.aliases, ["dq"]), handmade);
check("親の children に出る", equal((await call(tagUrl("ゲーム"))).body.children?.map((c: any) => c.slug), ["ff14", "ドラクエ"]));

for (const slug of ["old-game", "new-game", "newest-game", "side-game"]) await addCategory(slug);
await addCategory("未公開", "pending");
const aliasTo = (slug: string, to: string, headers: Record<string, string> = admin) => call(`/api/site/admin/tags/${encodeURIComponent(slug)}/alias`, json({ to }, headers));
check("別名の統合は鍵が要る", (await aliasTo("old-game", "new-game", {})).status === 401);
check("無いタグは統合できない", (await aliasTo("nothing", "new-game")).status === 404);
for (const [name, slug, to, reason] of [
  ["無い統合先", "old-game", "nothing", "ありません"],
  ["自分自身", "old-game", "old-game", "同じタグ"],
  ["公開していない統合先", "old-game", "未公開", "公開していない"],
  ["取込元の語があるタグ", "日本の地名", "海外の地名", "取込元"],
  ["子のあるタグ", "ゲーム", "new-game", "子のある"],
  ["子から最上位へ", "ff14", "new-game", "親が違う"],
  ["最上位から子へ", "new-game", "ff14", "親が違う"],
]) {
  const answer = await aliasTo(slug!, to!);
  check(`統合を断る: ${name}`, answer.status === 422 && answer.body.detail?.includes(reason), [answer.status, answer.body]);
}

const oldA = await register([["えー", "別名の語A", "old-game"], ["びー", "別名の語B", "old-game"]]);
const oldB = await register([["えー", "別名の語A", "new-game"], ["しー", "別名の語C", "new-game"]]);
await releaseAll();
const snapshot = async () => [
  await d1("SELECT id, slug, alias_of, merged_at, dirty, updated_at FROM tags ORDER BY id"),
  await d1("SELECT word_id, tag_id, source_id, added_at, removed_at FROM word_tags WHERE source_id = 1 ORDER BY word_id, tag_id"),
];
const untouched = await snapshot();
await d1("CREATE TRIGGER fail_alias BEFORE UPDATE OF alias_of ON tags BEGIN SELECT RAISE(ABORT, 'test'); END");
const oldRelease = () => call(`${tagUrl("old-game")}/releases/1?group=open`);
const released = await oldRelease();
const broken = await aliasTo("old-game", "new-game");
await d1("DROP TRIGGER fail_alias");
check("統合の途中の失敗は何も残さない", broken.status === 500 && equal(await snapshot(), untouched), [broken.status, broken.body]);
const twice = await Promise.all([aliasTo("old-game", "new-game"), aliasTo("old-game", "new-game")]);
check("同時の統合", twice.every((r) => r.status === 200 && equal(r.body.aliases, ["old-game"])), twice.map((r) => [r.status, r.body]));
const merged = await snapshot();
const repeat = await aliasTo("old-game", "new-game");
check("統合の繰り返しは何も変えない", equal(repeat.body, { aliases: ["old-game"], ok: true, to: "new-game" }) && equal(await snapshot(), merged), repeat.body);
check("元タグの行は残る", (await d1("SELECT COUNT(*) AS n FROM word_tags WHERE tag_id = (SELECT id FROM tags WHERE slug = 'old-game') AND removed_at IS NULL"))[0].n === 2);
check("統合先の語", equal(await surfaces("new-game"), ["別名の語A", "別名の語B", "別名の語C"]), await surfaces("new-game"));
for (const suffix of ["", "/words?group=open&q=a", "/releases", "/releases/latest"]) {
  const moved = await call(`${tagUrl("old-game")}${suffix}`);
  check(`別名は 308 ${suffix}`, moved.status === 308 && moved.headers.get("Location") === `${tagUrl("new-game")}${suffix}`, [moved.status, moved.headers.get("Location")]);
}
const keptRelease = await oldRelease();
check("別名でも版は転送せずに返す", released.status === 200 && released.body.files?.length > 0 && keptRelease.status === 200 && equal(keptRelease.body, released.body), [released.status, keptRelease.status, keptRelease.body]);
const keptFile = await fetch(new URL(keptRelease.body.files?.[0]?.url ?? "/", base));
check("別名の版のファイルは取得できる", keptFile.ok, keptFile.status);
check("別名の無い版は 404", (await call(`${tagUrl("old-game")}/releases/99?group=open`)).status === 404);
check("別名で検索すると統合先", equal(await found("q=old-game"), ["new-game"]), await found("q=old-game"));
check("一覧に別名は出ない", !(await found("limit=200")).includes("old-game"));
const wordB = (await call(`/api/v1/submissions/${oldA}`)).body.items?.[1]?.word_id;
check("語のタグは統合先だけ", equal((await call(`/api/v1/words/${wordB}`)).body.tags, ["new-game"]));
await releaseAll();
const publishedA = (await call(`/api/v1/submissions/${oldA}`)).body.items?.map((i: any) => i.published);
check("別名に投稿した語の公開版は、語が入った統合先の版", equal(publishedA, [{ tag: "new-game", version: 1 }, { tag: "new-game", version: 2 }]), publishedA);

await register([["でぃー", "別名の語D", "old-game"]]);
check("統合後の別名への投稿は統合先に付く", (await surfaces("new-game")).includes("別名の語D"), await surfaces("new-game"));
const wordD = (await d1("SELECT id FROM words WHERE surface = '別名の語D'"))[0].id;
check("別名の行は増えない", equal(await liveRows("別名の語D"), ["new-game"]), await liveRows("別名の語D"));

const chained = await aliasTo("new-game", "newest-game");
check("別名を持つタグの統合は付け替える", chained.status === 200 && equal(chained.body.aliases, ["new-game", "old-game"]), chained.body);
const hop = await call(tagUrl("old-game"));
check("付け替えた別名は 1 回で転送", hop.status === 308 && hop.headers.get("Location") === tagUrl("newest-game"), [hop.status, hop.headers.get("Location")]);
const moved = await aliasTo("old-game", "side-game");
check("別のタグへ統合済みは断る", moved.status === 422 && moved.body.detail?.includes("すでに"), moved.body);
const toAlias = await aliasTo("side-game", "old-game");
check("別名は統合先にできない", toAlias.status === 422 && toAlias.body.detail?.includes("別名は"), toAlias.body);
const hiddenAlias = await aliasTo("未公開", "newest-game");
const lower = await call(tagUrl("未公開").toLowerCase());
check("公開前のまま統合した別名も転送", hiddenAlias.status === 200 && lower.status === 308 && lower.headers.get("Location") === tagUrl("newest-game"), [hiddenAlias.body, lower.status, lower.headers.get("Location")]);
check("2 段の統合後の語", equal(await surfaces("newest-game"), ["別名の語A", "別名の語B", "別名の語C", "別名の語D"]), await surfaces("newest-game"));

check("無い語の非公開は 404", (await call("/api/site/admin/words/999999999/hide", json({}, admin))).status === 404);
await call(`/api/site/admin/words/${wordD}/hide`, json({}, admin));
check("通報で隠した語は統合先から消える", !(await surfaces("newest-game")).includes("別名の語D"));
await call(`/api/site/admin/words/${wordD}/unhide`, json({}, admin));
check("戻した語は統合先に出る", (await surfaces("newest-game")).includes("別名の語D"));

await withdrawAll(oldA);
await withdrawAll(oldA);
const left = await surfaces("newest-game");
check("取り下げは写した行にも効き、他の投稿がある語は残る", !left.includes("別名の語B") && left.includes("別名の語A"), left);
check("写した語は元の行も残らない", equal(await liveRows("別名の語B"), []), await liveRows("別名の語B"));
await withdrawAll(oldB);
check("最後の投稿を取り下げると消える", !(await surfaces("newest-game")).includes("別名の語A"));
await releaseAll();
check("統合先の版の語数は現在の語と同じ", (await call(tagUrl("newest-game"))).body.groups?.open?.word_count === (await surfaces("newest-game")).length);

for (const slug of ["moto", "saki"]) await addCategory(slug);
const motoBatch = await register([["えー", "語A", "moto"], ["びー", "語B", "moto"]]);
const sakiBatch = await register([["びー", "語B", "saki"]]);
const bothBatch = await register([["しー", "語C", "moto"], ["しー", "語C", "saki"]]);
await withdrawAll(motoBatch, [0]);
await withdrawAll(sakiBatch);
check("統合の前は統合先の語が消えている", equal(await surfaces("saki"), ["語C"]), await surfaces("saki"));
check("消えた行のあるタグの統合", (await aliasTo("moto", "saki")).status === 200);
check("消えた行は写さず、統合先の消えた行は戻る", equal(await surfaces("saki"), ["語B", "語C"]), await surfaces("saki"));
const revived = await d1("SELECT wt.added_at = m.merged_at AS marked FROM word_tags wt JOIN words w ON w.id = wt.word_id JOIN tags t ON t.id = wt.tag_id JOIN tags m ON m.slug = 'moto' WHERE t.slug = 'saki' AND w.surface = '語B' AND wt.removed_at IS NULL");
check("戻した行は写した行と同じ印が付く", equal(revived, [{ marked: 1 }]), revived);
const bothAfter = await register([["でぃー", "語D", "moto"], ["でぃー", "語D", "saki"]]);
check("統合後に別名と統合先の両方に送った語は 1 行", equal(await surfaces("saki"), ["語B", "語C", "語D"]) && equal(await liveRows("語D"), ["saki"]), [await surfaces("saki"), await liveRows("語D")]);
await withdrawAll(motoBatch, [1]);
await withdrawAll(bothBatch);
await withdrawAll(bothAfter);
check("戻った行も取り下げで消える", equal(await surfaces("saki"), []), await surfaces("saki"));
const live = (await d1("SELECT COUNT(*) AS n FROM word_tags wt JOIN words w ON w.id = wt.word_id WHERE w.surface IN ('語A', '語B', '語C', '語D') AND wt.removed_at IS NULL"))[0].n;
check("元タグにも生きた行が残らない", live === 0, live);

const stored = (extra = "") => d1(`SELECT id, kind, tag_id, reason, status FROM reports WHERE word_id = ${wordD}${extra} ORDER BY id`);
const newest = (await d1("SELECT id FROM tags WHERE slug = 'newest-game'"))[0].id;
let invalidIp = 100;
const badReport = async (name: string, body: object, detail?: string) => {
  const answer = await report(wordD, body, `203.0.113.${++invalidIp}`);
  check(name, answer.status === 422 && answer.body.code === "invalid_request" && (!detail || answer.body.detail?.includes(detail)), [answer.status, answer.body]);
};
await badReport("指摘の種類が無ければ 422", {});
await badReport("知らない種類は 422", { kind: "reason" });
await badReport("「その他」は内容が要る", { kind: "other" });
await badReport("「その他」は空白だけの内容も断る", { kind: "other", detail: "   " });
await badReport("内容は 480 文字まで", { kind: "reading", detail: "あ".repeat(481) });
await badReport("カテゴリの指摘は、カテゴリを選ぶ", { kind: "category" }, "選んでください");
await badReport("カテゴリの指摘は、空のカテゴリも断る", { kind: "category", tag: " " }, "選んでください");
await badReport("知らないカテゴリは 422", { kind: "category", tag: "no-such-category" }, "入っていません");
await badReport("語が入っていないカテゴリは 422", { kind: "category", tag: "アニメ" }, "入っていません");
check("422 は何も保存しない", (await stored()).length === 0, await stored());
check("語が無ければ 404", (await report(999_999_999, { kind: "reading" }, "203.0.113.21")).status === 404);
check("古い形の本文は、理由が空なら 422", (await report(wordD, { reason: "  " }, "203.0.113.22")).status === 422);

const viaAlias = await report(wordD, { kind: "category", tag: "old-game" }, "203.0.113.23");
check("別名の slug でカテゴリを指摘できる", viaAlias.status === 201, viaAlias.body);
const byAlias = await stored();
check("別名の slug は正本で保存する", byAlias.length === 1 && byAlias[0].kind === "category" && byAlias[0].tag_id === newest && byAlias[0].status === "open" && byAlias[0].reason === "", byAlias);
const viaCanonical = await report(wordD, { kind: "category", tag: "newest-game", detail: "後から" }, "203.0.113.23");
check("同じ投稿元の同じカテゴリは 201 のまま 1 件", viaCanonical.status === 201 && (await stored()).length === 1, [viaCanonical.status, await stored()]);
check("別の投稿元は別の行", (await report(wordD, { kind: "category", tag: "newest-game" }, "203.0.113.24")).status === 201 && (await stored()).length === 2);
check("同じ語・投稿元でも、種類が違えば別の行", (await report(wordD, { kind: "surface" }, "203.0.113.23")).status === 201 && (await stored()).length === 3);
const shown = (await call("/api/site/admin/pending", { headers: admin })).body.reports.find((r: any) => r.id === byAlias[0].id);
check("一覧のカテゴリは正本の slug", shown?.tag === "newest-game" && shown.kind === "category" && shown.status === "open", shown);

const dropped = await report(wordD, { kind: "offensive", tag: "newest-game", detail: "内容" }, "203.0.113.25");
const droppedRow = (await stored(" AND kind = 'offensive'"))[0];
check("category 以外の種類に付いた tag は捨てる", dropped.status === 201 && droppedRow.tag_id === null && droppedRow.reason === "内容", droppedRow);
check("「その他」は内容を保存する", (await report(wordD, { kind: "other", detail: "  くわしく  " }, "203.0.113.26")).status === 201 && (await stored(" AND kind = 'other'"))[0].reason === "くわしく");
const oldForm = await report(wordD, { reason: "古い画面の理由" }, "203.0.113.27");
const legacyRow = (await stored(" AND kind IS NULL"))[0];
check("古い形の本文は、AI に渡さず保留で保存する", oldForm.status === 201 && legacyRow.status === "held" && legacyRow.reason === "古い画面の理由" && legacyRow.tag_id === null, [oldForm.status, legacyRow]);
const reportList = (await call("/api/site/admin/pending", { headers: admin })).body.reports;
check("保留が先に並ぶ", reportList.findIndex((r: any) => r.status === "held") === 0 && reportList.find((r: any) => r.id === legacyRow.id)?.kind === null, reportList.map((r: any) => [r.id, r.status]));

const limitIp = "203.0.113.30";
check("上限の手前は受け付ける", (await report(wordD, { kind: "reading" }, limitIp)).status === 201);
const hash = (await d1(`SELECT source_hash FROM reports WHERE word_id = ${wordD} AND kind = 'reading' ORDER BY id DESC LIMIT 1`))[0].source_hash;
await d1(`WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 19) INSERT INTO reports (word_id, kind, reason, source_hash, status, created_at) SELECT ${wordD}, 'private', '', '${hash}', 'dismissed', ${NOW} FROM n`);
const overLimit = await report(wordD, { kind: "surface" }, limitIp);
check("21 件目は 429", overLimit.status === 429 && overLimit.body.code === "rate_limited", [overLimit.status, overLimit.body]);
check("上限では、重複した指摘も 429", (await report(wordD, { kind: "reading" }, limitIp)).status === 429);
check("上限のとき何も保存しない", (await d1(`SELECT COUNT(*) AS n FROM reports WHERE source_hash = '${hash}'`))[0].n === 20);
await d1(`UPDATE reports SET created_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days') WHERE source_hash = '${hash}'`);
check("24 時間を過ぎれば数えない", (await report(wordD, { kind: "surface" }, limitIp)).status === 201);
await d1(`UPDATE reports SET status = 'dismissed', created_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-40 days') WHERE source_hash = '${hash}' AND kind = 'surface'`);
check("30 日を過ぎた指摘は、同じ組でも受け付ける", (await report(wordD, { kind: "surface" }, limitIp)).status === 201 && (await d1(`SELECT COUNT(*) AS n FROM reports WHERE source_hash = '${hash}' AND kind = 'surface'`))[0].n === 2);
await d1(`UPDATE reports SET created_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-40 days') WHERE source_hash = '${hash}'`);
check("検査待ちの指摘は、30 日を過ぎても重複にする", (await report(wordD, { kind: "surface" }, limitIp)).status === 201 && (await d1(`SELECT COUNT(*) AS n FROM reports WHERE source_hash = '${hash}' AND kind = 'surface'`))[0].n === 2);

const decide = (id: number | string, action: unknown) => call(`/api/site/admin/reports/${id}/decide`, json({ action }, admin));
const reportTarget = byAlias[0].id as number;
check("判定は鍵が要る", (await call(`/api/site/admin/reports/${reportTarget}/decide`, json({ action: "keep" }))).status === 401);
check("無い指摘は 404", (await decide(999_999_999, "keep")).status === 404);
check("知らない操作は 422", (await decide(reportTarget, "delete")).status === 422);
const plain = (await stored(" AND kind = 'surface'"))[0].id;
check("カテゴリ以外の指摘に out・parent は使えない", (await decide(plain, "out")).status === 422 && (await decide(plain, "parent")).status === 422);
check("最上位のカテゴリの指摘に parent は使えない", (await decide(reportTarget, "parent")).status === 422);
check("422 は何も変えない", (await stored(` AND id = ${reportTarget}`))[0].status === "open" && (await surfaces("newest-game")).includes("別名の語D"));
const keptReport = await decide(reportTarget, "keep");
const keptRow = (await d1(`SELECT status, check_result FROM reports WHERE id = ${reportTarget}`))[0];
check("keep は退ける", keptReport.status === 200 && keptRow.status === "dismissed" && equal(JSON.parse(keptRow.check_result), { by: "admin", v: "keep" }), [keptReport.body, keptRow]);
const sameCategory = (await stored(` AND kind = 'category' AND id <> ${reportTarget}`)).map((r) => r.status);
check("同じ系統の指摘も同じ判定にする", sameCategory.length === 1 && sameCategory.every((s) => s === "dismissed"), sameCategory);
const hidden = await decide(plain, "hide");
check("hide は語を非公開にし、系統の指摘を accepted にする", hidden.status === 200 && !(await surfaces("newest-game")).includes("別名の語D") && (await call(`/api/v1/words/${wordD}`)).body.removed === "hidden", await call(`/api/v1/words/${wordD}`));
const hiddenRow = (await d1(`SELECT status, check_result FROM reports WHERE id = ${plain}`))[0];
check("管理者の判定の記録", hiddenRow.status === "accepted" && equal(JSON.parse(hiddenRow.check_result), { by: "admin", v: "hide" }), hiddenRow);
const hiddenAgain = await decide(plain, "hide");
check("何度呼んでも同じ結果", hiddenAgain.status === 200 && (await call(`/api/v1/words/${wordD}`)).body.removed === "hidden" && (await d1(`SELECT status FROM reports WHERE id = ${plain}`))[0].status === "accepted");
check("keep で非公開を戻す", (await decide(plain, "keep")).status === 200 && (await surfaces("newest-game")).includes("別名の語D") && (await d1(`SELECT status FROM reports WHERE id = ${plain}`))[0].status === "dismissed");

for (const slug of ["family", "merge-open", "merge-open-to", "merge-out", "merge-out-to", "merge-live", "merge-live-to", "merge-back", "merge-back-to"]) await addCategory(slug);
for (const slug of ["sib-a", "sib-b"]) {
  await d1(`INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at) SELECT '${slug}', '${slug}', 'public', id, ${NOW}, ${NOW} FROM tags WHERE slug = 'family'`);
}
const idOf = async (surface: string): Promise<number> => (await d1(`SELECT id FROM words WHERE surface = '${surface}'`))[0].id;
let reporter = 150;
const pointOut = async (surface: string, body: { kind: string; tag?: string }) => {
  const word = await idOf(surface);
  await report(word, body, `203.0.113.${++reporter}`);
  return (await d1(`SELECT id FROM reports WHERE word_id = ${word} ORDER BY id DESC LIMIT 1`))[0].id as number;
};
const sourced = async (surface: string) => (await d1(`SELECT COUNT(*) AS n FROM word_sources ws JOIN words w ON w.id = ws.word_id WHERE w.surface = '${surface}' AND ws.removed_at IS NULL`))[0].n as number;

const goneA = await register([["はんてい", "判定の語1", "sib-a"]]);
await register([["はんてい", "判定の語1", "sib-b"]]);
const goneReport = await pointOut("判定の語1", { kind: "category", tag: "sib-a" });
await decide(goneReport, "out");
await withdrawAll(goneA);
await decide(goneReport, "keep");
check("keep は、投稿が取り下げられたカテゴリを戻さない", equal(await liveRows("判定の語1"), ["family", "sib-b"]), await liveRows("判定の語1"));
await register([["はんてい", "判定の語1", "sib-a"]]);
check("戻さなかったカテゴリへの再投稿は受け入れる", (await surfaces("sib-a")).includes("判定の語1"), await liveRows("判定の語1"));

const twiceOut = await register([["はんてい", "判定の語2", "sib-a"]]);
const twiceReport = await pointOut("判定の語2", { kind: "category", tag: "sib-a" });
await decide(twiceReport, "out");
await withdrawAll(twiceOut);
await decide(twiceReport, "out");
await register([["はんてい", "判定の語2", "sib-a"]]);
check("もう一度 out にしたカテゴリには、再投稿で戻らない", equal(await liveRows("判定の語2"), []), await liveRows("判定の語2"));

const keptOut = await register([["はんてい", "判定の語7", "sib-a"]]);
const keptOutReport = await pointOut("判定の語7", { kind: "category", tag: "sib-a" });
await decide(keptOutReport, "out");
await withdrawAll(keptOut);
await decide(keptOutReport, "keep");
await decide(keptOutReport, "out");
await register([["はんてい", "判定の語7", "sib-a"]]);
check("keep を挟んで out に戻したカテゴリにも、再投稿で戻らない", equal(await liveRows("判定の語7"), []), await liveRows("判定の語7"));

const goneFirst = await register([["はんてい", "判定の語8", "sib-a"]]);
const goneFirstReport = await pointOut("判定の語8", { kind: "category", tag: "sib-a" });
await withdrawAll(goneFirst);
await decide(goneFirstReport, "out");
await register([["はんてい", "判定の語8", "sib-a"]]);
await register([["はんてい", "判定の語8", "sib-b"]]);
check("取り下げた後の out も、同じカテゴリと兄弟への再投稿を断る", equal(await liveRows("判定の語8"), []), await liveRows("判定の語8"));
await decide(goneFirstReport, "keep");
await register([["はんてい", "判定の語8", "sib-a"]]);
check("取り下げた後の out を keep で戻せば、再投稿を受け入れる", (await surfaces("sib-a")).includes("判定の語8"), await liveRows("判定の語8"));

await d1(`INSERT INTO words (reading, surface, pos) VALUES ('はんてい', '判定の語9', 'noun')`);
const importedWord = await idOf("判定の語9");
await d1(`INSERT INTO word_sources (word_id, source_id, added_at) VALUES (${importedWord}, 2, ${NOW})`);
await d1(`INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT ${importedWord}, id, 2, ${NOW} FROM tags WHERE slug = 'sib-a'`);
const importedReport = await pointOut("判定の語9", { kind: "category", tag: "sib-a" });
const importedState = async () => (await d1(`SELECT removed_at IS NULL AS live, removed_reason AS reason FROM word_tags WHERE word_id = ${importedWord}`))[0];
for (const table of ["word_tags", "word_sources"]) await d1(`UPDATE ${table} SET removed_at = ${NOW}, removed_reason = 'source_removed' WHERE word_id = ${importedWord}`);
await decide(importedReport, "out");
check("取込元から消えた語も、out で外した印が付く", equal(await importedState(), { live: 0, reason: "report" }), await importedState());
await decide(importedReport, "keep");
check("keep は、取込元に無い語を戻さず、後の取込で戻せる形にする", equal(await importedState(), { live: 0, reason: "source_removed" }), await importedState());
await decide(importedReport, "out");
await d1(`UPDATE word_sources SET removed_at = NULL, removed_reason = NULL WHERE word_id = ${importedWord}`);
await decide(importedReport, "keep");
check("取込元にある語は keep で戻る", equal(await importedState(), { live: 1, reason: null }), await importedState());

const leaving = await register([["はんてい", "判定の語3", "sib-a"]]);
const staying = await register([["はんてい", "判定の語3", "sib-a"]]);
const stayReport = await pointOut("判定の語3", { kind: "category", tag: "sib-a" });
await decide(stayReport, "out");
await withdrawAll(leaving);
await decide(stayReport, "keep");
check("残る人の語は keep で一覧に戻る", (await surfaces("sib-a")).includes("判定の語3") && (await sourced("判定の語3")) === 1, await liveRows("判定の語3"));
await withdrawAll(staying);
check("残りも取り下げると出典まで消える", equal(await liveRows("判定の語3"), []) && (await sourced("判定の語3")) === 0, await liveRows("判定の語3"));

await register([["はんてい", "判定の語4", "merge-open"]]);
const openReport = await pointOut("判定の語4", { kind: "category", tag: "merge-open" });
await aliasTo("merge-open", "merge-open-to");
await decide(openReport, "out");
check("受付中の指摘の判定は、統合先に効く", !(await surfaces("merge-open-to")).includes("判定の語4"), await liveRows("判定の語4"));

await register([["はんてい", "判定の語5", "merge-out"]]);
const outReport = await pointOut("判定の語5", { kind: "category", tag: "merge-out" });
await decide(outReport, "out");
await aliasTo("merge-out", "merge-out-to");
await decide(outReport, "keep");
check("統合前に外した語は、keep で統合先に出る", (await surfaces("merge-out-to")).includes("判定の語5"), await liveRows("判定の語5"));

await d1(`INSERT INTO tags (slug, name, status, parent_id, created_at, updated_at) SELECT 'merge-live-child', 'merge-live-child', 'public', id, ${NOW}, ${NOW} FROM tags WHERE slug = 'merge-live-to'`);
await register([["はんてい", "判定の語10", "merge-live"], ["はんてい", "判定の語11", "merge-live"]]);
await register([["はんてい", "判定の語10", "merge-live-child"], ["はんてい", "判定の語12", "merge-live-child"]]);
const liveReport = await pointOut("判定の語10", { kind: "category", tag: "merge-live" });
await decide(liveReport, "out");
const dirtyOf = async (slug: string) => (await d1(`SELECT dirty FROM tags WHERE slug = '${slug}'`))[0].dirty as number;
const dirtyBefore = [await dirtyOf("merge-live-to"), await dirtyOf("merge-live-child")];
check("統合の前は、外した語が統合先とその子で公開中", equal(await liveRows("判定の語10"), ["merge-live-child", "merge-live-to"]), await liveRows("判定の語10"));
await aliasTo("merge-live", "merge-live-to");
check("統合元で外した語は、統合先とその子からも外れる", equal(await liveRows("判定の語10"), []), await liveRows("判定の語10"));
check("外していない語は、統合先とその子に残る", equal(await surfaces("merge-live-to"), ["判定の語11", "判定の語12"]) && equal(await surfaces("merge-live-child"), ["判定の語12"]), [await surfaces("merge-live-to"), await surfaces("merge-live-child")]);
const dirtyAfter = [await dirtyOf("merge-live-to"), await dirtyOf("merge-live-child")];
check("語が外れた統合先とその子は、版を作り直す", dirtyAfter.every((n, i) => n > dirtyBefore[i]), [dirtyBefore, dirtyAfter]);
const mergeMarks = await d1("SELECT DISTINCT wt.removed_at = m.merged_at AS marked, wt.removed_reason AS reason FROM word_tags wt JOIN words w ON w.id = wt.word_id JOIN tags t ON t.id = wt.tag_id JOIN tags m ON m.slug = 'merge-live' WHERE w.surface = '判定の語10' AND t.slug <> 'merge-live'");
check("統合で外した行には、統合の時刻が付く", equal(mergeMarks, [{ marked: 1, reason: "report" }]), mergeMarks);
await register([["はんてい", "判定の語10", "merge-live-to"]]);
check("統合で外した語は、再投稿で戻らない", equal(await liveRows("判定の語10"), []), await liveRows("判定の語10"));
await decide(liveReport, "keep");
check("統合で外した語は、keep で統合先とその子に戻る", (await surfaces("merge-live-to")).includes("判定の語10") && (await surfaces("merge-live-child")).includes("判定の語10"), await liveRows("判定の語10"));

await register([["はんてい", "判定の語13", "merge-back"]]);
await register([["はんてい", "判定の語13", "merge-back-to"]]);
const backReport = await pointOut("判定の語13", { kind: "category", tag: "merge-back-to" });
await decide(backReport, "out");
await aliasTo("merge-back", "merge-back-to");
check("統合先で外した語は、統合元の行でも戻らない", equal(await liveRows("判定の語13"), []), await liveRows("判定の語13"));
await decide(backReport, "keep");
check("統合先で外した語は、keep で統合先に戻る", (await surfaces("merge-back-to")).includes("判定の語13"), await liveRows("判定の語13"));

await register([["はんてい", "判定の語6", "sib-a"]]);
const wordHide = await pointOut("判定の語6", { kind: "offensive" });
const categoryHide = await pointOut("判定の語6", { kind: "category", tag: "sib-a" });
await decide(wordHide, "hide");
await decide(categoryHide, "hide");
await decide(wordHide, "keep");
check("別の系統の hide が残る間は非公開のまま", !(await surfaces("sib-a")).includes("判定の語6"), await surfaces("sib-a"));
await decide(categoryHide, "keep");
check("どの系統の hide も無くなれば公開に戻る", (await surfaces("sib-a")).includes("判定の語6"), await surfaces("sib-a"));
google.stop();
const unreachable = await google.login(base, "user-c");
check("窓口に届かないときもログイン失敗の画面へ", unreachable.status === 303 && unreachable.location === "/me?login=failed" && !unreachable.cookie, [unreachable.status, unreachable.location]);
rmSync(out, { recursive: true, force: true });
console.log(`failures=${failures}`);
process.exit(failures ? 1 : 0);
