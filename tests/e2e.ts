// 手元の wrangler dev に対して、一通りの流れを確かめる。
//
// 空の .wrangler/state に `bun run db:local` と東京都の取込を行い、
// `node_modules/.bin/wrangler dev --port 8799 --ip 127.0.0.1` を起動してから `bun tests/e2e.ts`。
// 書き込みは 1 分に 10 回までなので、続けて 2 回は流せない。
import { $ } from "bun";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const base = "http://127.0.0.1:8799";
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
const json = (body: unknown, headers: Record<string, string> = {}): RequestInit => ({
  method: "POST",
  headers: { "Content-Type": "application/json", Origin: base, ...headers },
  body: JSON.stringify(body),
});
const cron = (expression: string) => call(`/cdn-cgi/handler/scheduled?cron=${encodeURIComponent(expression)}`);

for (let i = 0; ; i++) {
  try {
    if ((await fetch(`${base}/api/v1/meta`)).ok) break;
  } catch {}
  if (i > 300) throw new Error("server did not start");
  await Bun.sleep(1000);
}

await cron("*/5 * * * *");
const tags = await call("/api/v1/tags");
check("タグ一覧", tags.status === 200 && tags.body.items?.[0]?.slug === "place-13" && tags.body.items[0].latest_version === 1, tags.body);
await cron("*/5 * * * *");
check("変更が無ければ版は増えない", (await call("/api/v1/tags/place-13")).body.latest_version === 1);
const detail = await call("/api/v1/tags/place-13");
check("タグ詳細", detail.body.groups?.open?.word_count > 1000, detail.body);
const etag = detail.headers.get("ETag")!;
check("ETag 304", (await call("/api/v1/tags/place-13", { headers: { "If-None-Match": etag } })).status === 304);
const latest = await call("/api/v1/tags/place-13/releases/latest");
check("latest は 302", latest.status === 302 && latest.headers.get("Location")!.includes("/releases/1?group=open"), [latest.status, latest.headers.get("Location")]);
const release = await call("/api/v1/tags/place-13/releases/1");
check("版のファイル 4 形式", release.body.files?.length === 4, release.body);
for (const file of release.body.files ?? []) {
  const bytes = new Uint8Array(await (await fetch(file.url)).arrayBuffer());
  const hash = new Bun.CryptoHasher("sha256").update(bytes).digest("hex");
  check(`sha256 ${file.format}`, hash === file.sha256 && bytes.length === file.bytes, [hash, file]);
  await Bun.write(`${out}/${file.format}.zip`, bytes);
  mkdirSync(`${out}/${file.format}`, { recursive: true });
  await $`tar -xf ${file.format}.zip -C ${file.format}`.cwd(out).quiet();
}
const words = await call("/api/v1/tags/place-13/words?limit=2");
check("語の一覧と続き", words.body.items?.length === 2 && !!words.body.next_cursor, words.body);
const next = await call(`/api/v1/tags/place-13/words?limit=2&cursor=${words.body.next_cursor}`);
check("続きは別の語", next.body.items?.[0]?.id !== words.body.items?.[1]?.id, next.body);
check("空の cursor は最初のページ", (await call("/api/v1/tags/place-13/words?group=open&cursor=")).body.items?.length === 50);
check("語の詳細", (await call(`/api/v1/words/${words.body.items?.[0]?.id}`)).body.tags?.[0] === "place-13");
check("limit の範囲外は 422", (await call("/api/v1/tags?limit=0")).status === 422);
check("無いタグは 404", (await call("/api/v1/tags/nothing")).status === 404);

const submission = {
  words: [
    { reading: "テストタンゴ", surface: "試験単語", pos: "noun", tags: ["ためし"] },
    { reading: "でんわ", surface: "090-1234-5678", pos: "noun", tags: ["ためし"] },
  ],
  terms_version: "2026-12-draft",
  turnstile_token: "XXXX.DUMMY.TOKEN.XXXX",
};
check("他の Origin は 403", (await call("/api/site/submissions", json(submission, { Origin: "https://example.com" }))).status === 403);
const sent = await call("/api/site/submissions", json(submission));
check("投稿", sent.status === 201 && sent.body.queued === 1 && sent.body.rejected?.[0]?.code === "personal_info", sent.body);
const batch = sent.body.batch_id;
check("検査待ち", (await call(`/api/v1/submissions/${batch}`)).body.items?.[0]?.status === "queued");

const weekly = await cron("0 0 * * MON");
check("週次の検査", weekly.status === 200, weekly.body);
await cron("0 0 * * MON");
const accepted = await call(`/api/v1/submissions/${batch}`);
check("受け入れ", accepted.body.items?.[0]?.status === "accepted" && !!accepted.body.items[0].word_id, accepted.body);
check("承認前の新しいタグは非公開", (await call(`/api/v1/tags/${encodeURIComponent("ためし")}`)).status === 404);

const admin = { Authorization: "Bearer local-development-only-admin-token-0001" };
check("管理は鍵が要る", (await call("/api/site/admin/pending")).status === 401);
check("承認待ちの一覧", (await call("/api/site/admin/pending", { headers: admin })).body.tags?.[0]?.slug === "ためし");
await call(`/api/site/admin/tags/${encodeURIComponent("ためし")}/approve`, json({}, admin));
await call(`/api/site/admin/tags/${encodeURIComponent("ためし")}/approve`, json({}, admin));
await cron("*/5 * * * *");
const published = await call(`/api/v1/tags/${encodeURIComponent("ためし")}`);
check("承認後に公開", published.body.groups?.open?.word_count === 1, published.body);
const after = await call(`/api/v1/submissions/${batch}`);
check("公開された版が分かる", after.body.items?.[0]?.published?.version === 1, after.body);

const wrong = await call(`/api/v1/submissions/${batch}/withdraw`, json({}, { Authorization: "Bearer wrong" }));
check("違う鍵は 401", wrong.status === 401, wrong.body);
const gone = await call(`/api/v1/submissions/${batch}/withdraw`, json({}, { Authorization: `Bearer ${sent.body.withdraw_token}` }));
check("取り下げ", gone.body.items?.[0]?.status === "withdrawn", gone.body);
const again = await call(`/api/v1/submissions/${batch}/withdraw`, json({}, { Authorization: `Bearer ${sent.body.withdraw_token}` }));
check("2 回目の取り下げも同じ結果", again.body.items?.[0]?.status === "withdrawn", again.body);
await cron("*/5 * * * *");
const emptied = await call(`/api/v1/tags/${encodeURIComponent("ためし")}`);
check("取り下げ後の版は空", emptied.body.latest_version === 2 && !emptied.body.groups?.open, emptied.body);

const wordId = words.body.items?.[0]?.id;
const reported = await call("/api/site/reports", json({ word_id: wordId, reason: "確認用", turnstile_token: "XXXX.DUMMY.TOKEN.XXXX" }));
check("通報", reported.status === 201, reported.body);
const repeated = await call("/api/site/reports", json({ word_id: wordId, reason: "確認用", turnstile_token: "XXXX.DUMMY.TOKEN.XXXX" }));
check("同じ通報の繰り返し", repeated.status === 201, repeated.body);

for (const path of ["/", "/tags/place-13", "/submit", "/main.js", "/parser.wasm", "/style.css"]) {
  const response = await fetch(base + path, { headers: { "Sec-Fetch-Mode": "navigate" } });
  check(`画面 ${path}`, response.status === 200 && !!response.headers.get("Content-Security-Policy"), response.status);
}
// 書き込みの回数制限が戻るのを待つ
await Bun.sleep(61_000);
const same = { ...submission, words: [{ reading: "カサナリ", surface: "重複語", pos: "noun", tags: ["かさなり"] }] };
const first = await call("/api/site/submissions", json(same));
await cron("0 0 * * MON");
const firstWord = (await call(`/api/v1/submissions/${first.body.batch_id}`)).body.items?.[0]?.word_id;
check("承認前の語は読めない", !!firstWord && (await call(`/api/v1/words/${firstWord}`)).status === 404, firstWord);
const second = await call("/api/site/submissions", json(same));
await cron("0 0 * * MON");
const dup = await call(`/api/v1/submissions/${second.body.batch_id}`);
check("重複も受け入れる", dup.body.items?.[0]?.status === "accepted" && dup.body.items[0].code === "duplicate", dup.body);
await call(`/api/site/admin/tags/${encodeURIComponent("かさなり")}/approve`, json({}, admin));
await cron("*/5 * * * *");
await call(`/api/v1/submissions/${first.body.batch_id}/withdraw`, json({}, { Authorization: `Bearer ${first.body.withdraw_token}` }));
await cron("*/5 * * * *");
const kept = await call(`/api/v1/tags/${encodeURIComponent("かさなり")}`);
check("他の投稿が残る語は消えない", kept.body.groups?.open?.word_count === 1, kept.body);
rmSync(out, { recursive: true, force: true });
console.log(`failures=${failures}`);
process.exit(failures ? 1 : 0);
