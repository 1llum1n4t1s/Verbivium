// AI 検査の通しの確認。Nuntius の代わりをこの中で立て、手元の wrangler dev を自分で起動する。
// 実際の AI は呼ばない。`.dev.vars`（README）と `bun run build` が要る。`bun tests/e2e-ai.ts` で流す。
import { $ } from "bun";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { startFakeGoogle, VARS } from "./fake-google";

const google = startFakeGoogle();
const root = join(import.meta.dir, "..");
const wrangler = join(root, "node_modules/.bin/wrangler.exe");
const env = { ...process.env, CI: "true", WRANGLER_HIDE_BANNER: "true" };
const base = "http://127.0.0.1:8797";
const state = mkdtempSync(join(tmpdir(), "verbivium-e2e-ai-"));
let failures = 0;
const check = (name: string, ok: boolean, detail?: unknown) => {
  if (!ok) failures++;
  console.log(`${ok ? "OK  " : "NG  "}${name}${ok ? "" : " " + JSON.stringify(detail)?.slice(0, 400)}`);
};

// Nuntius の代わり。語句や希望の名前に含まれる印で、判定を返す
let mode: "normal" | "limit" | "no-session" | "expired-once" = "normal";
let sessions = 0;
let chats: any[][] = [];
// 届いた希望の名前の判定の要求（失敗させたものも数える）
let asked: any[] = [];
// この回数を超える希望の名前の判定は 429 にする
let failAfter: number | undefined;
// 答えた呼び出しの順（希望の名前の判定か、語の検査か）
let order: string[] = [];
let whileJudging: (() => Promise<unknown>) | undefined;
const CODES = ["hold", "reading", "pos", "private", "offensive"];
const reply = (text: string) => Response.json({ text, stopReason: "end_turn" }, { headers: { "x-hikyaku-model": "anthropic/test" } });
const decide = ({ categories, request }: { categories: any[]; request: string }) => {
  const number = (name: string) => categories.find((c) => c.name === name)?.n;
  if (request.includes("broken")) return "判定できません";
  if (request.startsWith("bad")) return "bad";
  if (request.startsWith("same")) return `c${number("アニメ")}`;
  if (request.startsWith("child")) return `p${number("ゲーム")}`;
  return "new";
};
const fake = Bun.serve({
  hostname: "127.0.0.1",
  port: 8798,
  async fetch(request) {
    const path = new URL(request.url).pathname;
    const body: any = await request.json();
    if (path === "/v1/verbivium/session") {
      sessions++;
      if (mode === "no-session" || body.serviceKey !== "test-key") return new Response("", { status: 401 });
      return Response.json({ token: `token-${sessions}` });
    }
    const data = JSON.parse(`{${body.messages[0].content.split("<data>{")[1].replace(/<\/data>$/, "")}`);
    const classifying = body.system.includes("カテゴリの希望名");
    if (classifying) asked.push(data);
    if (mode === "limit" || (classifying && failAfter !== undefined && asked.length > failAfter)) return new Response("", { status: 429 });
    // この名前は、何度尋ねても失敗する
    if (classifying && data.request.startsWith("error")) return new Response("", { status: 500 });
    if (mode === "expired-once") {
      mode = "normal";
      return new Response("", { status: 401 });
    }
    order.push(classifying ? "category" : "words");
    if (!classifying) chats.push(data.items);
    await whileJudging?.();
    if (classifying) return reply(decide(data));
    const { items } = data;
    return reply(
      items.some((i: any) => i.surface.includes("broken"))
        ? "判定できません"
        : items
            .slice(0, items.some((i: any) => i.surface.startsWith("partial")) && items.length > 1 ? 1 : items.length)
            .map((i: any) => `${i.n} ${i.surface.startsWith("fixpos") ? "fix proper-noun" : CODES.find((c) => i.surface.startsWith(c)) ?? "ok"}`).join("\n"),
    );
  },
});

const d1 = (...args: string[]) => $`${wrangler} d1 ${args} --local --persist-to ${state}`.cwd(root).env(env).quiet();
await d1("migrations", "apply", "verbivium");
const server = Bun.spawn(
  [wrangler, "dev", "--port", "8797", "--ip", "127.0.0.1", "--local-upstream", "127.0.0.1:8797", "--persist-to", state,
    "--var", "AI_CHECK:nuntius", "--var", "SUBMISSIONS:on", "--var", "NUNTIUS_BASE_URL:http://127.0.0.1:8798/v1/verbivium", "--var", "NUNTIUS_SERVICE_KEY:test-key", ...VARS],
  { cwd: root, env, stdout: "ignore", stderr: "ignore" },
);

// 書き込みの回数制限に当たらないよう、送るたびに投稿元を変える
let client = 0;
const post = async (path: string, body: unknown, headers: Record<string, string> = {}) => {
  const response = await fetch(base + path, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: base, "CF-Connecting-IP": `192.0.2.${++client}`, ...headers },
    body: JSON.stringify(body),
  });
  return { status: response.status, body: (await response.json()) as any };
};
const ADMIN = { Authorization: "Bearer local-development-only-admin-token-0001" };
let session = "";
let termsVersion = "";
const send = async (words: { surface: string; pos?: string; category?: string; category_request?: string }[]) => {
  const sent = await post(
    "/api/site/submissions",
    {
      words: words.map((word) => ({ reading: "テスト", pos: "noun", ...word })),
      terms_version: termsVersion,
      turnstile_token: "XXXX.DUMMY.TOKEN.XXXX",
    },
    { Cookie: session },
  );
  if (sent.status !== 201) throw new Error(`投稿に失敗: ${sent.status} ${JSON.stringify(sent.body)}`);
  return sent.body as { batch_id: string };
};
const submit = (...surfaces: string[]) => send(surfaces.map((surface) => ({ surface, category: "アニメ" })));
// 「その他」の投稿。表記は、語の検査の判定の印と重ならないものにする
let serial = 0;
const wanted = (name: string) => ({ surface: `w${++serial}`, category_request: name });
const items = async (batch: string) => ((await (await fetch(`${base}/api/v1/submissions/${batch}`)).json()) as any).items;
const statuses = async (batch: string) => (await items(batch)).map((i: any) => `${i.status}:${i.code ?? ""}`).join();
const query = async (sql: string) => JSON.parse((await d1("execute", "verbivium", "--json", "--command", sql)).stdout.toString())[0].results as any[];
const sql = (command: string) => d1("execute", "verbivium", "--command", command);
const id = (batch: string) => batch.replace(/[^0-9a-f]/g, "");
const rowsOf = async (batch: string) =>
  (await query(`SELECT surface, status, reject_code, check_result, tags, category_request FROM submissions WHERE batch_id = '${id(batch)}' ORDER BY idx`)) as
    { surface: string; status: string; reject_code: string | null; check_result: string | null; tags: string; category_request: string | null }[];
const tagCount = async () => (await query("SELECT COUNT(*) AS n FROM tags"))[0].n as number;
const clear = () => {
  chats = [];
  asked = [];
  order = [];
  sessions = 0;
};
const cron = async (expression: string) => {
  clear();
  await fetch(`${base}/cdn-cgi/handler/scheduled?cron=${encodeURIComponent(expression)}`);
};
const review = async () => {
  clear();
  return post("/api/site/admin/review", {}, ADMIN);
};

try {
  for (let i = 0; ; i++) {
    if (await fetch(`${base}/api/v1/meta`).then((r) => r.ok, () => false)) break;
    if (i > 300) throw new Error("server did not start");
    await Bun.sleep(1000);
  }

  session = (await google.login(base, "ai-user")).cookie;
  termsVersion = ((await (await fetch(`${base}/api/site/config`)).json()) as any).terms_version;

  await review();
  check("待ちが無ければ呼ばない", sessions === 0, sessions);

  check("手動の検査は鍵が要る", (await post("/api/site/admin/review", {})).status === 401);
  const manual = await submit("manualword");
  const ran = await post("/api/site/admin/review", {}, ADMIN);
  check("手動の検査で判定する", ran.status === 200 && (await items(manual.batch_id))[0].status === "accepted", ran);

  const all = await submit("okword", "holdword", "readingword", "posword", "privateword", "offensiveword");
  await review();
  const judged = await items(all.batch_id);
  check("受け入れ・保留・却下", judged.map((i: any) => `${i.status}:${i.code ?? ""}`).join() === "accepted:,queued:,rejected:invalid_reading,rejected:invalid_pos,rejected:personal_info,rejected:inappropriate", judged);
  const stored = await rowsOf(all.batch_id);
  check("保留は held で理由を持たない", stored[1].status === "held" && stored[1].reject_code === null, stored);
  check("判定役の記録", stored[0].check_result === '{"by":"anthropic/test","v":"ok"}', stored);
  check("DB の id や投稿元は送らない", Object.keys(chats[0][0]).sort().join() === "category,n,pos,reading,surface", chats[0][0]);

  const fixing = await send([
    { surface: "fixposword", category: "アニメ" },
    { surface: "fixposshort", pos: "short-reading", category: "アニメ" },
  ]);
  await review();
  const fixedRows = await query(`SELECT pos, status, reject_code, check_result, word_id FROM submissions WHERE batch_id = '${id(fixing.batch_id)}' ORDER BY idx`);
  const fixedWord = await query(`SELECT pos FROM words WHERE id = ${Number(fixedRows[0].word_id)}`);
  check("品詞だけ違う語は直して受け入れる", fixedRows[0].status === "accepted" && fixedRows[0].pos === "proper-noun" && fixedWord[0]?.pos === "proper-noun" && fixedRows[0].check_result === '{"by":"anthropic/test","v":"ok","pos":"noun"}', [fixedRows, fixedWord]);
  check("short-reading の語は品詞を直さず却下", fixedRows[1].status === "rejected" && fixedRows[1].reject_code === "invalid_pos" && fixedRows[1].pos === "short-reading", fixedRows);

  const mixed = await submit("goodword", "brokenword");
  await review();
  let result = await rowsOf(mixed.batch_id);
  check("使えない出力は分けて尋ね直す", chats.length === 3 && result[0].status === "accepted", [chats.length, result]);
  check("判定が出ない語は待ちのまま数える", result[1].status === "queued" && result[1].check_result!.startsWith('{"fail":1,"at":'), result);
  await review();
  result = await rowsOf(mixed.batch_id);
  check("2 回目で保留", result[1].status === "held" && result[1].check_result!.includes('"failed"'), result);

  const partial = await submit("partialword", "otherword");
  await review();
  result = await rowsOf(partial.batch_id);
  check("番号の欠けた出力も分けて尋ね直す", chats.length === 3 && result.every((r) => r.status === "accepted"), [chats.length, result]);

  const waiting = await submit("laterword");
  mode = "limit";
  await review();
  result = await rowsOf(waiting.batch_id);
  check("上限では何も変えない", result[0].status === "queued" && result[0].check_result === null, result);
  mode = "no-session";
  await review();
  check("認証できなければ尋ねない", chats.length === 0 && (await items(waiting.batch_id))[0].status === "queued");
  mode = "expired-once";
  await review();
  check("期限切れは認証し直す", sessions === 2 && (await items(waiting.batch_id))[0].status === "accepted", sessions);

  const many = await submit(...Array.from({ length: 150 }, (_, i) => `many${i}`));
  await review();
  check("100 語ずつ尋ねる", chats.map((c) => c.length).join() === "100,50" && (await items(many.batch_id)).every((i: any) => i.status === "accepted"), chats.map((c) => c.length));

  const gone = await submit("goneword");
  whileJudging = () => post(`/api/site/me/submissions/${gone.batch_id}/withdraw`, {}, { Cookie: session });
  await review();
  whileJudging = undefined;
  check("尋ねている間の取り下げは上書きしない", (await items(gone.batch_id))[0].status === "withdrawn", await items(gone.batch_id));

  // 「その他」の希望の名前。失敗した名前は何も変えずに残り、やり直せる
  const others = await send([
    wanted("samething"), wanted("childthing"), wanted("newthing"), wanted("newthing"), wanted("badthing"),
    { surface: "ffword", category: "ff14" },
  ]);
  const before = await tagCount();
  const untouched = (rows: Awaited<ReturnType<typeof rowsOf>>) =>
    rows.every((r) => r.status === "queued" && r.check_result === null && r.tags === (r.category_request ? "[]" : '["ff14"]'));
  mode = "limit";
  const limited = await review();
  result = await rowsOf(others.batch_id);
  check("希望の名前の判定が上限なら 3 回で打ち切り、何も変えない", limited.status !== 200 && asked.length === 3 && chats.length === 0 && untouched(result) && (await tagCount()) === before, [limited.status, asked.length, chats.length, result]);
  mode = "no-session";
  await review();
  // 認証は、希望の名前で 3 回、語の検査で 1 回
  check("希望の名前も、認証できなければ尋ねない", sessions === 4 && asked.length === 0 && untouched(await rowsOf(others.batch_id)), [sessions, asked]);
  mode = "normal";
  failAfter = 1;
  const partly = await review();
  failAfter = undefined;
  const firstChats = chats.flat();
  result = await rowsOf(others.batch_id);
  check(
    "途中で失敗しても、済んだ名前は残り、語の検査は進む",
    partly.status !== 200 && asked.map((a) => a.request).join() === "newthing,samething,childthing,badthing" && chats.length === 1 && (await tagCount()) === before + 1 &&
      result.map((r) => r.status).join() === "queued,queued,accepted,accepted,queued,accepted" && result.filter((r) => r.status === "queued").every((r) => r.tags === "[]" && r.check_result === null),
    [asked.map((a) => a.request), chats.length, result],
  );
  await review();
  const judgedNames = asked.map((a) => a.request);
  const sent = asked[0];
  check("済んだ名前は尋ね直さず、残りを 1 つずつ尋ねる", judgedNames.join() === "samething,childthing,badthing", judgedNames);
  check("希望の名前を決めてから語を検査する", order.join() === "category,category,category,words", order);
  check(
    "判定に渡すのは一覧と希望の名前だけ",
    Object.keys(sent).sort().join() === "categories,request" && sent.categories.every((c: any) => Object.keys(c).every((key) => ["n", "name", "parent", "aliases"].includes(key))),
    sent,
  );
  check("決まった語は同じ回で公開し、使えない名前は却下する", (await statuses(others.batch_id)) === "accepted:,accepted:,accepted:,accepted:,rejected:invalid_category,accepted:", await statuses(others.batch_id));
  result = await rowsOf(others.batch_id);
  check("却下の記録", result[4].check_result === '{"by":"anthropic/test","v":"bad_category"}' && result[4].category_request === "badthing", result[4]);
  const labels = result.map((r) => [...firstChats, ...chats.flat()].find((i: any) => i.surface === r.surface)?.category);
  check("語の検査に渡すカテゴリの名前", JSON.stringify(labels) === JSON.stringify(["アニメ", "ゲーム › childthing", "newthing", "newthing", undefined, "ゲーム › FF14"]), labels);
  const alias = await query("SELECT a.created_by, t.slug AS target FROM tags a JOIN tags t ON t.id = a.alias_of WHERE a.slug = 'samething'");
  check("同じ意味の名前は別名になる", alias[0]?.target === "アニメ" && alias[0]?.created_by === "ai" && result[0].tags === '["アニメ"]', [alias, result[0]]);
  const made = await query("SELECT t.slug, t.created_by, p.slug AS parent FROM tags t LEFT JOIN tags p ON p.id = t.parent_id WHERE t.slug IN ('childthing', 'newthing', 'badthing') ORDER BY t.slug");
  check(
    "子と最上位のカテゴリを作り、使えない名前は作らない",
    made.map((t) => `${t.slug}:${t.created_by}:${t.parent ?? ""}`).join() === "childthing:ai:ゲーム,newthing:ai:",
    made,
  );
  const tagsOf = async (surface: string) =>
    (await query(`SELECT t.slug FROM word_tags wt JOIN words w ON w.id = wt.word_id JOIN tags t ON t.id = wt.tag_id WHERE w.surface = '${surface}' AND wt.removed_at IS NULL`)).map((r) => r.slug).sort().join();
  const members = [await tagsOf(result[1].surface), await tagsOf("ffword")];
  check("子の語は親にも入る", members[0] === ["childthing", "ゲーム"].sort().join() && members[1] === ["ff14", "ゲーム"].sort().join(), members);
  const count = await tagCount();
  await review();
  check("もう一度流しても尋ねず、増えない", asked.length === 0 && chats.length === 0 && (await tagCount()) === count, [asked.length, chats.length]);

  const spelled = await send([wanted("Shinki"), wanted("ＳＨＩＮＫＩ")]);
  await review();
  result = await rowsOf(spelled.batch_id);
  check("表記だけが違う名前は、AI に尋ねず同じカテゴリに入れる", asked.length === 1 && result.every((r) => r.status === "accepted" && r.tags === '["shinki"]'), [asked.length, result]);

  const broken = await send([wanted("brokencat")]);
  await review();
  result = await rowsOf(broken.batch_id);
  check("判定が出ない名前は待ちのまま数える", result[0].status === "queued" && result[0].tags === "[]" && result[0].check_result!.startsWith('{"cfail":1,"at":'), result);
  await review();
  result = await rowsOf(broken.batch_id);
  check("2 回目で保留", result[0].status === "held" && result[0].check_result === '{"by":"anthropic/test","v":"category_failed"}', result);
  check("保留は公開の状態では待ち", (await statuses(broken.batch_id)) === "queued:", await statuses(broken.batch_id));
  const listed = (await (await fetch(`${base}/api/site/admin/pending`, { headers: ADMIN })).json()) as any;
  const entry = listed.requests?.find((r: any) => r.name === "brokencat");
  check("管理の一覧に保留の名前が出る", entry?.queued === 0 && entry?.held === 1, listed);
  await review();
  check("保留の名前は尋ね直さない", asked.length === 0, asked);
  // README の、保留を戻す SQL
  await sql("UPDATE submissions SET status = 'queued', tags = json_array('アニメ'), check_result = NULL, checked_at = NULL WHERE status = 'held' AND tags = '[]' AND category_request = 'brokencat'");
  await review();
  check("カテゴリを指定して戻すと検査する", asked.length === 0 && (await statuses(broken.batch_id)) === "accepted:", await statuses(broken.batch_id));

  const cancelled = await send([wanted("gonecat")]);
  whileJudging = () => post(`/api/site/me/submissions/${cancelled.batch_id}/withdraw`, {}, { Cookie: session });
  await review();
  whileJudging = undefined;
  result = await rowsOf(cancelled.batch_id);
  check("判定の間に取り下げた語は、そのまま取り下げる", result[0].status === "withdrawn" && result[0].tags === "[]" && result[0].category_request === null, result);

  const failing = await send([wanted("errorcat"), wanted("errorcat")]);
  const passing = await send([wanted("sameafter"), { surface: "aftererr", category: "アニメ" }]);
  const failedOnce = await review();
  const passed = await statuses(passing.batch_id);
  const failedTwice = await review();
  result = await rowsOf(failing.batch_id);
  check(
    "いつも失敗する名前は、他の名前と語の検査を止めず、保留にも数えない",
    failedOnce.status !== 200 && failedTwice.status !== 200 && passed === "accepted:,accepted:" && asked.map((a) => a.request).join() === "errorcat" &&
      result.every((r) => r.status === "queued" && r.tags === "[]" && r.check_result === null),
    [failedOnce.status, failedTwice.status, passed, result],
  );
  await post(`/api/site/me/submissions/${failing.batch_id}/withdraw`, {}, { Cookie: session });

  // AI が 7 日間に作るのは 10 まで。ここまでに作った分は、数えない日付にする
  const aged = "strftime('%Y-%m-%dT%H:%M:%SZ','now','-8 days')";
  await sql(`UPDATE tags SET created_at = ${aged} WHERE created_by = 'ai'`);
  const capped = await send(Array.from({ length: 11 }, (_, i) => wanted(`cap${String(i).padStart(2, "0")}`)));
  const created = async () => (await query("SELECT COUNT(*) AS n FROM tags WHERE slug LIKE 'cap%'"))[0].n as number;
  await review();
  result = await rowsOf(capped.batch_id);
  check("1 回に判定する名前は 10 まで", asked.length === 10 && (await created()) === 10 && result[10].status === "queued" && result[10].check_result === null, [asked.length, result[10]]);
  await review();
  result = await rowsOf(capped.batch_id);
  check("週の上限を超える分は翌週に回し、失敗に数えない", asked.length === 1 && (await created()) === 10 && result[10].status === "queued" && result[10].tags === "[]" && result[10].check_result!.includes('"defer":"limit"') && !result[10].check_result!.includes("cfail"), [asked.length, result[10]]);
  await review();
  check("上限に達している間は、回した名前を尋ね直さない", asked.length === 0 && (await rowsOf(capped.batch_id))[10].status === "queued", asked);
  const kept = await send([wanted("keptname")]);
  await review();
  check("上限に達していても、まだ尋ねていない名前は尋ねる", asked.map((a) => a.request).join() === "keptname" && (await statuses(kept.batch_id)) === "queued:", asked);
  await sql("INSERT INTO tags (slug, name, status, created_at, updated_at) VALUES ('keptname', 'keptname', 'public', strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now'))");
  await review();
  check("回した名前が今あるカテゴリと同じなら、尋ねずに入れる", asked.length === 0 && (await statuses(kept.batch_id)) === "accepted:", [asked, await statuses(kept.batch_id)]);
  await sql(`UPDATE submissions SET created_at = ${aged} WHERE batch_id = '${id(capped.batch_id)}'`);
  await cron("*/15 * * * *");
  check("翌週に回した名前は、次の月曜まで定期で尋ねない", asked.length === 0, asked.length);
  await sql(`UPDATE tags SET created_at = ${aged} WHERE created_by = 'ai'`);
  await sql(`UPDATE submissions SET check_result = json_set(check_result, '$.at', ${aged}) WHERE batch_id = '${id(capped.batch_id)}' AND status = 'queued'`);
  await cron("*/15 * * * *");
  result = await rowsOf(capped.batch_id);
  check("翌週に作って公開する", asked.length === 1 && (await created()) === 11 && result.every((r) => r.status === "accepted"), [asked.length, result[10]]);

  // AI が 7 日間に作る別名は 30 まで。29 まで作った状態にする
  await sql(`UPDATE tags SET created_at = ${aged} WHERE created_by = 'ai'`);
  await sql("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 29) INSERT INTO tags (slug, name, status, alias_of, created_by, created_at, updated_at) SELECT 'filler' || i, 'filler' || i, 'public', (SELECT id FROM tags WHERE slug = 'アニメ'), 'ai', strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now') FROM n");
  const aliased = await send([wanted("samelast"), wanted("sameover")]);
  await review();
  result = await rowsOf(aliased.batch_id);
  const aliases = (await query("SELECT slug FROM tags WHERE slug IN ('samelast', 'sameover')")).map((a) => a.slug).join();
  check(
    "別名の上限を超えた分は、別名を作らずにカテゴリに入れる",
    asked.length === 2 && aliases === "samelast" && result.every((r) => r.status === "accepted" && r.tags === '["アニメ"]'),
    [asked.length, aliases, result],
  );

  const due = await submit("dueword");
  const dueStatus = async () => (await items(due.batch_id))[0].status;
  await cron("*/15 * * * *");
  check("月曜を過ぎるまで定期の検査は待つ", chats.length === 0 && (await dueStatus()) === "queued", chats.length);
  await cron("0 0 * * MON");
  check("週次の掃除は尋ねない", chats.length === 0 && (await dueStatus()) === "queued", chats.length);
  await sql(`UPDATE submissions SET created_at = ${aged} WHERE batch_id = '${id(due.batch_id)}'`);
  await cron("*/15 * * * *");
  check("月曜より前の投稿は定期で検査する", chats.length === 1 && (await dueStatus()) === "accepted", [chats.length, await dueStatus()]);

  const stuck = await submit("brokenlater");
  await sql(`UPDATE submissions SET created_at = ${aged} WHERE batch_id = '${id(stuck.batch_id)}'`);
  await cron("*/15 * * * *");
  const once = chats.length;
  await cron("*/15 * * * *");
  result = await rowsOf(stuck.batch_id);
  check("判定が出なかった語は、次の月曜まで定期で尋ね直さない", once === 1 && chats.length === 0 && result[0].status === "queued", [once, chats.length, result]);

  await submit(...Array.from({ length: 30 }, (_, i) => `broken${i}`));
  await review();
  check("使えない出力が続いたら打ち切る", chats.length === 10, chats.length);
} finally {
  await $`taskkill /PID ${server.pid} /T /F`.nothrow().quiet();
  fake.stop(true);
  google.stop();
  await Bun.sleep(2000);
  rmSync(state, { recursive: true, force: true });
}
console.log(`failures=${failures}`);
process.exit(failures ? 1 : 0);
