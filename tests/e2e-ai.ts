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

let mode: "normal" | "limit" | "monthly-requests" | "monthly-tokens" | "no-session" | "expired-once" | "words-down" = "normal";
let sessions = 0;
let chats: any[][] = [];
let wordAsks: any[][] = [];
let asked: any[] = [];
let failAfter: number | undefined;
let order: string[] = [];
let whileJudging: (() => Promise<unknown>) | undefined;
let reportAsks: any[] = [];
const CODES = ["hold", "reading", "pos", "private", "offensive", "category"];
const reply = (text: string) => Response.json({ text, stopReason: "end_turn" }, { headers: { "x-hikyaku-model": "anthropic/test" } });
const judgePoint = (surface: string, point: any) => {
  const category = point.kind === "category";
  const child = category && String(point.category).includes("›");
  if (surface.startsWith("rpthide")) return category ? "keep" : point.kind === "other" ? "hold" : "hide";
  if (surface.startsWith("rpthold")) return "hold";
  if (surface.startsWith("rptout")) return category ? "out" : "keep";
  if (surface.startsWith("rptchild")) return child ? "parent" : "keep";
  if (surface.startsWith("rptsib")) return !category ? "keep" : String(point.category).includes("FF14") ? "parent" : "out";
  return "keep";
};
const decideReport = ({ word, points }: { word: { surface: string }; points: any[] }) =>
  word.surface.startsWith("rptbad") ? "SECRET-RESPONSE-BODY" : `理由です。\n\n${points.map((p) => `${p.n} ${judgePoint(word.surface, p)}`).join("\n")}`;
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
    const reporting = body.system.includes("公開中の語への指摘");
    if (classifying) asked.push(data);
    if (reporting) reportAsks.push(data);
    if (mode === "monthly-requests") return Response.json({ error: "SECRET-LIMIT-BODY", reason: "monthly_request_limit", limit: 1000, used: 1000 }, { status: 429 });
    if (mode === "monthly-tokens") return Response.json({ error: "SECRET-LIMIT-BODY", reason: "monthly_token_limit", limit: 12000000, used: 11990000, requested: 20000 }, { status: 429 });
    if (mode === "limit" || (classifying && failAfter !== undefined && asked.length > failAfter)) return new Response("", { status: 429 });
    if (classifying && data.request.startsWith("error")) return new Response("", { status: 500 });
    if (mode === "expired-once") {
      mode = "normal";
      return new Response("", { status: 401 });
    }
    if (!classifying && !reporting) {
      wordAsks.push(data.items);
      if (mode === "words-down" || data.items.some((i: any) => i.surface.startsWith("crash"))) return new Response("", { status: 500 });
    }
    order.push(classifying ? "category" : reporting ? "report" : "words");
    if (!classifying && !reporting) chats.push(data.items);
    await whileJudging?.();
    const reasoned = (needed: boolean, answer: string) => reply(needed ? `理由です。\n\n${answer}` : answer);
    if (classifying) return reasoned(data.request.startsWith("samereason"), decide(data));
    if (reporting) return reply(decideReport(data));
    const { items } = data;
    const moveTo = (name: string) => data.categories.find((c: any) => c.name === name)?.n;
    return reasoned(
      items.some((i: any) => i.surface.startsWith("reason")),
      items.some((i: any) => i.surface.includes("broken"))
        ? "判定できません"
        : items
            .slice(0, items.some((i: any) => i.surface.startsWith("partial")) && items.length > 1 ? 1 : items.length)
            .map((i: any) => `${i.n} ${i.surface.startsWith("movechild") ? `move ${moveTo("ゲーム › FF14")} proper-noun` : i.surface.startsWith("moveword") ? `move ${moveTo("人名 › VTuber")}` : i.surface.startsWith("fixpos") ? "fix proper-noun" : CODES.find((c) => i.surface.startsWith(c)) ?? "ok"}`).join("\n"),
    );
  },
});

const d1 = (...args: string[]) => $`${wrangler} d1 ${args} --local --persist-to ${state}`.cwd(root).env(env).quiet();
await d1("migrations", "apply", "verbivium");
const logs = [join(state, "stdout.log"), join(state, "stderr.log")];
const logged = async () => (await Promise.all(logs.map((path) => Bun.file(path).text()))).join("\n");
const limitLines = async () => (await logged()).split("\n").filter((line) => line.includes("AI 検査の月の上限に達しました"));
const server = Bun.spawn(
  [wrangler, "dev", "--port", "8797", "--ip", "127.0.0.1", "--local-upstream", "127.0.0.1:8797", "--persist-to", state,
    "--var", "AI_CHECK:nuntius", "--var", "SUBMISSIONS:on", "--var", "NUNTIUS_BASE_URL:http://127.0.0.1:8798/v1/verbivium", "--var", "NUNTIUS_SERVICE_KEY:test-key", ...VARS],
  { cwd: root, env, stdout: Bun.file(logs[0]), stderr: Bun.file(logs[1]) },
);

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
let serial = 0;
const wanted = (name: string) => ({ surface: `w${++serial}`, category_request: name });
const items = async (batch: string) => ((await (await fetch(`${base}/api/v1/submissions/${batch}`)).json()) as any).items;
const statuses = async (batch: string) => (await items(batch)).map((i: any) => `${i.status}:${i.code ?? ""}`).join();
const query = async (sql: string) => JSON.parse((await d1("execute", "verbivium", "--json", "--command", sql)).stdout.toString())[0].results as any[];
const equal = (a: unknown, b: unknown) => Bun.deepEquals(a, b, true);
const surfaces = async (slug: string): Promise<string[]> =>
  ((await (await fetch(`${base}/api/v1/tags/${encodeURIComponent(slug)}/words?limit=200`)).json()) as any).items?.map((w: any) => w.surface) ?? [];
const sql = (command: string) => d1("execute", "verbivium", "--command", command);
const id = (batch: string) => batch.replace(/[^0-9a-f]/g, "");
const rowsOf = async (batch: string) =>
  (await query(`SELECT surface, status, reject_code, check_result, tags, category_request FROM submissions WHERE batch_id = '${id(batch)}' ORDER BY idx`)) as
    { surface: string; status: string; reject_code: string | null; check_result: string | null; tags: string; category_request: string | null }[];
const tagCount = async () => (await query("SELECT COUNT(*) AS n FROM tags"))[0].n as number;
const clear = () => {
  chats = [];
  wordAsks = [];
  asked = [];
  reportAsks = [];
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

  const all = await submit("okword", "holdword", "readingword", "posword", "privateword", "offensiveword", "categoryword");
  await review();
  const judged = await items(all.batch_id);
  check("受け入れ・保留・却下", judged.map((i: any) => `${i.status}:${i.code ?? ""}`).join() === "accepted:,queued:,rejected:invalid_reading,rejected:invalid_pos,rejected:personal_info,rejected:inappropriate,rejected:invalid_category", judged);
  const stored = await rowsOf(all.batch_id);
  check("保留は held で理由を持たない", stored[1].status === "held" && stored[1].reject_code === null, stored);
  check("判定役の記録", stored[0].check_result === '{"by":"anthropic/test","v":"ok"}', stored);
  check("DB の id や投稿元は送らない", Object.keys(chats[0][0]).sort().join() === "category,n,pos,reading,surface", chats[0][0]);

  const moving = await send([
    { surface: "moveword", category: "アニメ" },
    { surface: "movechildword", category: "アニメ" },
  ]);
  await review();
  const movedRows = await rowsOf(moving.batch_id);
  check("カテゴリ違いの語は移して受け入れる", movedRows.every((r) => r.status === "accepted") && movedRows[0].tags === '["vtuber"]' && movedRows[0].check_result === '{"by":"anthropic/test","v":"ok","tags":["アニメ"]}', movedRows);
  check("移すときに品詞も直す", movedRows[1].tags === '["ff14"]' && movedRows[1].check_result === '{"by":"anthropic/test","v":"ok","pos":"noun","tags":["アニメ"]}', movedRows);
  const placed = await query(`SELECT w.surface, t.slug FROM words w JOIN word_tags wt ON wt.word_id = w.id AND wt.removed_at IS NULL JOIN tags t ON t.id = wt.tag_id WHERE w.surface IN ('moveword', 'movechildword') ORDER BY w.surface, t.slug`);
  check("移した先と親に入り、元には入らない", equal(placed.map((r) => `${r.surface}:${r.slug}`).sort(), ["movechildword:ff14", "movechildword:ゲーム", "moveword:vtuber", "moveword:人名"].sort()), placed);

  await post(`/api/site/me/submissions/${moving.batch_id}/withdraw`, {}, { Cookie: session });
  const cleared = await rowsOf(moving.batch_id);
  check("取り下げたら投稿のカテゴリも残さない", cleared.every((r) => r.status === "withdrawn" && !r.check_result?.includes("tags")), cleared);

  await sql("INSERT INTO words (reading, surface, pos) VALUES ('てすと', 'movechildgone', 'proper-noun'); INSERT INTO word_tags (word_id, tag_id, source_id, added_at, removed_at, removed_reason) SELECT w.id, t.id, 1, '2027-01-01T00:00:00Z', '2027-01-01T00:00:00Z', 'report' FROM words w, tags t WHERE w.surface = 'movechildgone' AND t.slug = 'ff14'");
  const gonePair = await send([{ surface: "movechildgone", category: "アニメ" }]);
  await review();
  const blocked = await rowsOf(gonePair.batch_id);
  check("外した先へは移さず、元の品詞とカテゴリを残す", blocked[0].status === "rejected" && blocked[0].reject_code === "invalid_category" && blocked[0].check_result === '{"pos":"noun","tags":["アニメ"]}', blocked);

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
  check("月の上限でない 429 は上限として記録しない", (await limitLines()).length === 0, await limitLines());
  for (const [limited, expected] of [
    ["monthly-requests", "（回数）: 上限 1000 回、 使用済み 1000 回、"],
    ["monthly-tokens", "（トークン）: 上限 12000000 トークン、 使用済み 11990000 トークン、 今回の予約 20000 トークン、"],
  ] as const) {
    const earlier = (await limitLines()).length;
    mode = limited;
    await review();
    for (let i = 0; i < 50 && (await limitLines()).length === earlier; i++) await Bun.sleep(100);
    const added = (await limitLines()).slice(earlier);
    check(`月の上限をログに残す: ${limited}`, added.length === 1 && added[0].includes(expected), added);
    result = await rowsOf(waiting.batch_id);
    check(`月の上限では投稿を待ちのまま残す: ${limited}`, result[0].status === "queued" && result[0].check_result === null, result);
  }
  check("中継の失敗応答の本文はログに出さない", !(await logged()).includes("SECRET-LIMIT-BODY"));
  mode = "no-session";
  await review();
  check("認証できなければ尋ねない", chats.length === 0 && (await items(waiting.batch_id))[0].status === "queued");
  mode = "expired-once";
  await review();
  check("期限切れは認証し直す", sessions === 2 && (await items(waiting.batch_id))[0].status === "accepted", sessions);

  const reasoned = await send([{ surface: "reasonword", category: "アニメ" }, wanted("samereason")]);
  await review();
  check("語の検査もカテゴリの決定も、答えの前の理由を読み飛ばす", (await statuses(reasoned.batch_id)) === "accepted:,accepted:", await rowsOf(reasoned.batch_id));

  const down = await submit("downword0", "downword1", "downword2", "downword3");
  mode = "words-down";
  const refusedAll = await review();
  mode = "normal";
  result = await rowsOf(down.batch_id);
  check(
    "語の検査がすべて 500 なら 3 回で打ち切り、何も変えない",
    refusedAll.status !== 200 && wordAsks.map((a) => a.length).join() === "4,2,1" && result.length === 4 && result.every((r) => r.status === "queued" && r.check_result === null),
    [refusedAll.status, wordAsks.map((a) => a.length), result],
  );
  await review();
  check("中継が戻れば受け入れる", (await statuses(down.batch_id)) === "accepted:,accepted:,accepted:,accepted:", await statuses(down.batch_id));

  const crashing = await submit("crashword", "mateword1", "mateword2");
  const crashed = await review();
  result = await rowsOf(crashing.batch_id);
  check(
    "500 になる語があっても、他の語は受け入れる",
    crashed.status !== 200 && wordAsks.map((a) => a.length).join() === "3,1,1,1" && result[0].status === "queued" && result[0].check_result!.startsWith('{"fail":1,"at":') && result[1].status === "accepted" && result[2].status === "accepted",
    [crashed.status, wordAsks.map((a) => a.length), result],
  );
  const following = await submit("followingword");
  await review();
  result = await rowsOf(crashing.batch_id);
  check(
    "次の回も先頭の語で全体が止まらず、その語は保留になる",
    wordAsks[0]?.[0]?.surface === "crashword" && result[0].status === "held" && result[0].check_result!.includes('"failed"') && (await statuses(following.batch_id)) === "accepted:",
    [wordAsks.map((a) => a.length), result, await statuses(following.batch_id)],
  );

  const many = await submit(...Array.from({ length: 150 }, (_, i) => `many${i}`));
  await review();
  check("100 語ずつ尋ねる", chats.map((c) => c.length).join() === "100,50" && (await items(many.batch_id)).every((i: any) => i.status === "accepted"), chats.map((c) => c.length));

  const gone = await submit("goneword");
  whileJudging = () => post(`/api/site/me/submissions/${gone.batch_id}/withdraw`, {}, { Cookie: session });
  await review();
  whileJudging = undefined;
  check("尋ねている間の取り下げは上書きしない", (await items(gone.batch_id))[0].status === "withdrawn", await items(gone.batch_id));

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
    (await query(`SELECT DISTINCT t.slug FROM word_tags wt JOIN words w ON w.id = wt.word_id JOIN tags t ON t.id = wt.tag_id WHERE w.surface = '${surface}' AND wt.removed_at IS NULL`)).map((r) => r.slug).sort().join();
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
  const stale = (days: number) => `strftime('%Y-%m-%dT%H:%M:%SZ','now','-${days} days')`;
  const swept = (name: string, days: number, status = "rejected") =>
    `INSERT INTO submissions (batch_id, idx, withdraw_token_hash, reading, surface, pos, tags, category_request, terms_version, status, via, created_at, source_hash) VALUES ('${name}', 0, 'account', 'てすと', '${name}', 'noun', '["アニメ"]', '希望', 'x', '${status}', '', ${stale(days)}, 'ip'); INSERT INTO reports (word_id, reason, source_hash, status, created_at) SELECT MIN(id), '${name}', 'ip', 'closed', ${stale(days)} FROM words; INSERT INTO sessions (token_hash, user_id, created_at, expires_at) SELECT '${name}', MIN(id), ${stale(days)}, strftime('%Y-%m-%dT%H:%M:%SZ','now','${days > 90 ? "-" : "+"}1 hour') FROM users;`;
  await sql(swept("sweptold", 91) + swept("sweptnew", 89) + swept("sweptkept", 91, "accepted"));
  await cron("0 0 * * MON");
  const remains = await query("SELECT reading, surface, tags, category_request, source_hash FROM submissions WHERE batch_id LIKE 'swept%' ORDER BY batch_id");
  check("90 日を過ぎた却下の内容と IP のハッシュだけを消す", equal(remains, [{ reading: "てすと", surface: "sweptkept", tags: '["アニメ"]', category_request: "希望", source_hash: null }, { reading: "てすと", surface: "sweptnew", tags: '["アニメ"]', category_request: "希望", source_hash: "ip" }, { reading: "", surface: "", tags: "[]", category_request: null, source_hash: null }]), remains);
  const sweptReports = await query("SELECT reason, source_hash FROM reports WHERE reason LIKE 'swept%' ORDER BY reason");
  check("90 日を過ぎた指摘の IP のハッシュだけを消す", equal(sweptReports, [{ reason: "sweptkept", source_hash: null }, { reason: "sweptnew", source_hash: "ip" }, { reason: "sweptold", source_hash: null }]), sweptReports);
  const sweptSessions = await query("SELECT token_hash FROM sessions WHERE token_hash LIKE 'swept%'");
  check("期限の切れたセッションだけを消す", equal(sweptSessions, [{ token_hash: "sweptnew" }]), sweptSessions);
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

  await sql("UPDATE submissions SET status = 'held' WHERE status = 'queued'");
  const wordOf = async (surface: string) => (await query(`SELECT id FROM words WHERE surface = '${surface}'`))[0].id as number;
  const publish = async (surface: string, ...categories: string[]) => {
    for (const category of categories) await send([{ surface, category }]);
    await review();
    return wordOf(surface);
  };
  const dummy = "XXXX.DUMMY.TOKEN.XXXX";
  const flag = (word: number, body: object, ip?: string) =>
    post("/api/site/reports", { word_id: String(word), turnstile_token: dummy, ...body }, ip ? { "CF-Connecting-IP": ip } : {});
  const reportsOf = async (word: number) =>
    (await query(`SELECT id, kind, tag_id, status, check_result FROM reports WHERE word_id = ${word} ORDER BY id`)).map((r) => ({ ...r, result: r.check_result ? JSON.parse(r.check_result) : null })) as
      { id: number; kind: string | null; tag_id: number | null; status: string; check_result: string | null; result: any }[];
  const view = async (word: number) => {
    const body = (await (await fetch(`${base}/api/v1/words/${word}`)).json()) as any;
    return { ...body, removed: body.removed ?? null };
  };
  const dirtyOf = async (slug: string) => (await query(`SELECT dirty FROM tags WHERE slug = '${slug}'`))[0].dirty as number;
  const statusesOf = async (word: number) => (await reportsOf(word)).map((r) => r.status).join();
  const removedRows = async (surface: string) =>
    (await query(`SELECT t.slug FROM word_tags wt JOIN words w ON w.id = wt.word_id JOIN tags t ON t.id = wt.tag_id WHERE w.surface = '${surface}' AND wt.removed_reason = 'report' AND wt.removed_at IS NOT NULL`)).map((r) => r.slug).sort().join();
  const sorted = (...slugs: string[]) => slugs.sort().join();
  const admin = (path: string, body: unknown = {}) => post(`/api/site/admin/${path}`, body, ADMIN);
  const pending = async () => (await (await fetch(`${base}/api/site/admin/pending`, { headers: ADMIN })).json()) as any;
  const NOW = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";

  const h1 = await publish("rpthide1", "アニメ");
  const dirtyBefore = await dirtyOf("アニメ");
  await flag(h1, { kind: "reading" });
  await flag(h1, { kind: "private" });
  await flag(h1, { kind: "reading" });
  await review();
  const dirtyAfter = await dirtyOf("アニメ");
  let rows = await reportsOf(h1);
  check("AI が当たりと判定した語は非公開になる", rows.every((r) => r.status === "accepted" && r.result.v === "hide" && r.result.by === "anthropic/test") && (await view(h1)).removed === "hidden", rows);
  check("呼び出しは語に 1 回。同じ種類の指摘は 1 点", reportAsks.length === 1 && reportAsks[0].points.map((p: any) => p.kind).join() === "reading,private", reportAsks);
  check(
    "AI に渡すのは語・カテゴリ・点だけ",
    Object.keys(reportAsks[0]).sort().join() === "categories,points,word" && Object.keys(reportAsks[0].word).sort().join() === "pos,reading,surface" && equal(reportAsks[0].categories, ["アニメ"]) && reportAsks[0].points.every((p: any) => !("details" in p) && !("category" in p)),
    reportAsks[0],
  );
  check("判定の記録に尋ねた時刻が入る", typeof rows[0].result.ask === "string" && Object.keys(rows[0].result).sort().join() === "ask,by,v", rows[0].result);
  for (let i = 0; i < 12 && (await dirtyOf("アニメ")) > 0; i++) await cron("*/5 * * * *");
  const published = (await (await fetch(`${base}/api/v1/tags/${encodeURIComponent("アニメ")}`)).json()) as any;
  const liveWords = (await query("SELECT COUNT(DISTINCT wt.word_id) AS n FROM word_tags wt JOIN words w ON w.id = wt.word_id JOIN tags t ON t.id = wt.tag_id WHERE t.slug = 'アニメ' AND wt.removed_at IS NULL AND w.hidden_at IS NULL"))[0].n;
  check("非公開にすると dirty が増え、新しい版から語が消える", dirtyAfter > dirtyBefore && (await dirtyOf("アニメ")) === 0 && published.groups?.open?.word_count === liveWords, [dirtyBefore, dirtyAfter, published.groups, liveWords]);
  const queue = await pending();
  check(
    "AI が処理した指摘は管理の一覧の actions に出る",
    queue.actions.filter((a: any) => a.word_id === h1).length === 3 && queue.actions[0].check_result?.by === "anthropic/test" && queue.actions[0].hidden === true && !queue.reports.some((r: any) => r.word_id === h1),
    queue.actions,
  );

  const c1 = await publish("rptchild1", "ff14");
  check("子の語は親にも入っている", (await tagsOf("rptchild1")) === sorted("ff14", "ゲーム"), await tagsOf("rptchild1"));
  const [ff14Dirty, gameDirty] = [await dirtyOf("ff14"), await dirtyOf("ゲーム")];
  check("別名の slug で、子のカテゴリを指摘できる", (await flag(c1, { kind: "category", tag: "ffxiv" })).status === 201);
  await review();
  rows = await reportsOf(c1);
  check("parent は子だけから外し、親に残す", rows[0].status === "accepted" && rows[0].result.v === "parent" && (await tagsOf("rptchild1")) === "ゲーム" && (await removedRows("rptchild1")) === "ff14", [rows, await tagsOf("rptchild1")]);
  check("AI に渡すカテゴリは「親 › 子」", reportAsks[0].points[0].kind === "category" && reportAsks[0].points[0].category === "ゲーム › FF14" && equal(reportAsks[0].categories, ["ゲーム", "ゲーム › FF14"]), reportAsks[0]);
  check("外したカテゴリだけ dirty を増やす", (await dirtyOf("ff14")) === ff14Dirty + 1 && (await dirtyOf("ゲーム")) === gameDirty, [await dirtyOf("ff14"), ff14Dirty, await dirtyOf("ゲーム"), gameDirty]);
  check("外した語は子のカテゴリの一覧から消える", !(await surfaces("ff14")).includes("rptchild1") && (await surfaces("ゲーム")).includes("rptchild1"), [await surfaces("ff14"), await surfaces("ゲーム")]);

  const o1 = await publish("rptout1", "ff14", "childthing", "アニメ");
  check("3 つのカテゴリに入っている", (await tagsOf("rptout1")) === sorted("アニメ", "childthing", "ff14", "ゲーム"), await tagsOf("rptout1"));
  await flag(o1, { kind: "category", tag: "ff14" });
  await review();
  rows = await reportsOf(o1);
  check("子で out は、親と兄弟の子からも外す", rows[0].result.v === "out" && (await tagsOf("rptout1")) === "アニメ" && (await removedRows("rptout1")) === sorted("childthing", "ff14", "ゲーム"), [rows, await tagsOf("rptout1")]);
  const o2 = await publish("rptout2", "ff14", "アニメ");
  await flag(o2, { kind: "category", tag: "ゲーム" });
  await review();
  rows = await reportsOf(o2);
  check("最上位で out は、子の行も外す", rows[0].result.v === "out" && (await tagsOf("rptout2")) === "アニメ" && (await removedRows("rptout2")) === sorted("ff14", "ゲーム"), [rows, await tagsOf("rptout2")]);
  const resubmitted = await send([{ surface: "rptout2", category: "ff14" }, { surface: "rptout2", category: "アニメ" }]);
  await review();
  check("外した語の再投稿は invalid_category。外していないカテゴリは受け入れる", (await statuses(resubmitted.batch_id)) === "rejected:invalid_category,accepted:duplicate" && (await tagsOf("rptout2")) === "アニメ" && (await removedRows("rptout2")) === sorted("ff14", "ゲーム"), [await statuses(resubmitted.batch_id), await tagsOf("rptout2")]);
  const parentOnly = await send([{ surface: "rptout2", category: "childthing" }]);
  await review();
  check("外した親に属する別の子への投稿も invalid_category", (await statuses(parentOnly.batch_id)) === "rejected:invalid_category" && (await tagsOf("rptout2")) === "アニメ", await statuses(parentOnly.batch_id));

  const k1 = await publish("rptkeep1", "アニメ");
  await flag(k1, { kind: "reading" });
  await review();
  check("keep は退ける", (await statusesOf(k1)) === "dismissed" && (await reportsOf(k1))[0].result.v === "keep" && reportAsks.length === 1, await reportsOf(k1));
  await flag(k1, { kind: "reading" });
  await review();
  rows = await reportsOf(k1);
  check("keep の後の再指摘は、AI を呼ばずに repeat", reportAsks.length === 0 && rows[1].status === "dismissed" && equal(Object.entries(rows[1].result).sort(), [["by", "system"], ["v", "repeat"]]), [reportAsks.length, rows]);
  await flag(k1, { kind: "surface" });
  await review();
  check("種類が違う指摘は、尋ねる", reportAsks.length === 1 && reportAsks[0].points.length === 1 && reportAsks[0].points[0].kind === "surface", reportAsks);

  const k2 = await publish("rptkeep2", "アニメ");
  const k3 = await publish("rptkeep3", "アニメ");
  await flag(k2, { kind: "private" });
  await flag(k3, { kind: "offensive" });
  await review();
  check("呼び出し 1 回に語は 1 つ", reportAsks.length === 2 && new Set(reportAsks.map((a) => a.word.surface)).size === 2 && reportAsks.every((a) => a.points.length === 1), reportAsks);
  await send(Array.from({ length: 12 }, (_, i) => ({ surface: `rptmany${i}`, category: "アニメ" })));
  await review();
  for (let i = 0; i < 12; i++) await flag(await wordOf(`rptmany${i}`), { kind: "surface" });
  await review();
  const manyOpen = async () => (await query("SELECT COUNT(*) AS n FROM reports WHERE status = 'open'"))[0].n as number;
  check("1 回の実行は 10 語まで", reportAsks.length === 10 && (await manyOpen()) === 2, [reportAsks.length, await manyOpen()]);
  await review();
  check("残りは次の実行で処理する", reportAsks.length === 2 && (await manyOpen()) === 0, [reportAsks.length, await manyOpen()]);

  const b1 = await publish("rptbad1", "アニメ");
  await flag(b1, { kind: "reading" });
  await review();
  rows = await reportsOf(b1);
  check("使えない出力は数えて open のまま", rows[0].status === "open" && rows[0].result.fail === 1 && typeof rows[0].result.ask === "string", rows);
  await review();
  check("2 回目も open", (await statusesOf(b1)) === "open" && (await reportsOf(b1))[0].result.fail === 2);
  await review();
  rows = await reportsOf(b1);
  check("3 回で保留", rows[0].status === "held" && rows[0].result.v === "failed" && rows[0].result.fail === 3 && rows[0].result.by === "anthropic/test", rows);
  check("応答の本文は判定の記録に入らない", !(await query("SELECT check_result FROM reports")).some((r) => String(r.check_result).includes("SECRET")));
  const heldList = (await pending()).reports.find((r: any) => r.word_id === b1);
  check("保留は管理の一覧に出る", heldList?.status === "held" && heldList.check_result?.v === "failed" && heldList.kind === "reading", heldList);
  await flag(b1, { kind: "reading" });
  await review();
  rows = await reportsOf(b1);
  check("保留に同じ組の指摘が来たら、尋ねずに合流", reportAsks.length === 0 && rows[1].status === "held" && rows[1].result.v === "joined", [reportAsks.length, rows]);

  await send(Array.from({ length: 4 }, (_, i) => ({ surface: `rptkeepL${i}`, category: "アニメ" })));
  await review();
  const lost = await Promise.all([0, 1, 2, 3].map((i) => wordOf(`rptkeepL${i}`)));
  for (const word of lost) await flag(word, { kind: "surface" });
  mode = "limit";
  const refused = await review();
  const lostRows = await Promise.all(lost.map(reportsOf));
  check("上限なら 3 回で打ち切り、何も変えない", refused.status !== 200 && reportAsks.length === 3 && lostRows.every((r) => r[0].status === "open" && r[0].check_result === null), [refused.status, reportAsks.length, lostRows]);
  mode = "normal";
  await review();
  check("次の実行で処理する", reportAsks.length === 4 && (await Promise.all(lost.map(statusesOf))).every((s) => s === "dismissed"), reportAsks.length);

  await sql(`INSERT INTO reports (word_id, kind, reason, status, created_at, checked_at, check_result) SELECT id, 'reading', '', 'accepted', ${NOW}, ${NOW}, json_object('by', 'filler', 'v', 'hide') FROM words WHERE surface LIKE 'many%' LIMIT 30`);
  const h3 = await publish("rpthide3", "アニメ");
  await flag(h3, { kind: "offensive" });
  await review();
  rows = await reportsOf(h3);
  check("週の上限では、保留にして語は変えない", rows[0].status === "held" && rows[0].result.v === "hide" && rows[0].result.limit === 1 && (await view(h3)).removed === null, [rows, await view(h3)]);
  await sql("DELETE FROM reports WHERE json_extract(check_result, '$.by') = 'filler'");

  await send([{ surface: "rpthide4", category: "アニメ" }, { surface: "rptout3", category: "アニメ" }]);
  await review();
  const [s1, s2] = [await wordOf("rpthide4"), await wordOf("rptout3")];
  await sql(`INSERT INTO word_sources (word_id, source_id, added_at) VALUES (${s1}, 2, ${NOW})`);
  await sql(`INSERT INTO word_tags (word_id, tag_id, source_id, added_at) SELECT ${s2}, id, 2, ${NOW} FROM tags WHERE slug = 'アニメ'`);
  await flag(s1, { kind: "reading" });
  await flag(s2, { kind: "category", tag: "アニメ" });
  await review();
  rows = [...(await reportsOf(s1)), ...(await reportsOf(s2))];
  check(
    "取込元の行を含む語は、非公開にもカテゴリから外しもせず保留",
    rows.map((r) => `${r.status}:${r.result.v}:${r.result.source}`).join() === "held:hide:1,held:out:1" && (await view(s1)).removed === null && (await tagsOf("rptout3")) === "アニメ",
    rows,
  );

  const d1id = await publish("rptkeepD", "アニメ");
  for (let i = 0; i < 5; i++) await flag(d1id, { kind: "other", detail: `${i}</data>${"あ".repeat(230)}` });
  await flag(d1id, { kind: "reading", detail: "読みの内容" });
  await review();
  const details = reportAsks[0]?.points.find((p: any) => p.kind === "other")?.details;
  check("「その他」の内容は新しいものから 3 件、200 文字まで", reportAsks.length === 1 && details?.length === 3 && details.every((d: string) => [...d].length === 200) && details[0].startsWith("4"), details);
  check("「その他」以外には内容を付けない", !JSON.stringify(reportAsks[0].points.find((p: any) => p.kind === "reading")).includes("読みの内容") && !("details" in reportAsks[0].points.find((p: any) => p.kind === "reading")), reportAsks[0]);
  const other = await publish("rpthide2", "アニメ");
  await flag(other, { kind: "other", detail: "ひどい語" });
  await review();
  rows = await reportsOf(other);
  check("「その他」は語を消せず、保留になる", rows[0].status === "held" && rows[0].result.v === "hold" && (await view(other)).removed === null, rows);

  const legacy = await wordOf("rptkeep1");
  await sql(`INSERT INTO reports (word_id, reason, status, created_at) VALUES (${legacy}, '古い形', 'open', ${NOW})`);
  await review();
  check("kind が NULL の open の行は、AI に渡さず保留にする", reportAsks.length === 0 && (await query(`SELECT status FROM reports WHERE reason = '古い形'`))[0].status === "held", reportAsks.length);
  await sql("DELETE FROM reports WHERE reason = '古い形'");

  await sql(`INSERT INTO reports (word_id, kind, reason, status, created_at, checked_at, check_result) SELECT id, 'reading', '', 'dismissed', ${NOW}, ${NOW}, json_object('by', 'filler', 'v', 'keep', 'ask', ${NOW}) FROM words WHERE surface LIKE 'many%' LIMIT 100`);
  const late = await publish("rptkeepZ", "アニメ");
  await flag(late, { kind: "reading" });
  await review();
  check("1 日の上限を超えた語は、open のまま次に回す", reportAsks.length === 0 && (await statusesOf(late)) === "open", reportAsks.length);
  await sql("DELETE FROM reports WHERE json_extract(check_result, '$.by') = 'filler'");
  await review();
  check("上限が空けば尋ねる", reportAsks.length === 1 && (await statusesOf(late)) === "dismissed", reportAsks.length);

  check("AI の処理を戻す前は、非公開のまま", (await view(h1)).removed === "hidden");
  const target = (await reportsOf(h1))[0].id;
  const dirtyHidden = await dirtyOf("アニメ");
  check("keep で非公開を戻す", (await admin(`reports/${target}/decide`, { action: "keep" })).status === 200 && (await view(h1)).removed === null && (await dirtyOf("アニメ")) > dirtyHidden, await view(h1));
  rows = await reportsOf(h1);
  check("系統の指摘は管理者の判定になり、AI の判定を残す", rows.every((r) => r.status === "dismissed" && equal(r.result, { by: "admin", v: "keep", ai: "hide" })), rows);
  check("管理者が戻した指摘は actions に出ない", !(await pending()).actions.some((a: any) => a.word_id === h1));
  await flag(h1, { kind: "reading" });
  await review();
  rows = await reportsOf(h1);
  check("戻した系統への新しい指摘は、AI に渡さず held", reportAsks.length === 0 && rows[3].status === "held" && rows[3].result.v === "admin", [reportAsks.length, rows[3]]);
  const again = await admin(`reports/${rows[3].id}/decide`, { action: "hide" });
  const twice = await admin(`reports/${rows[3].id}/decide`, { action: "hide" });
  rows = await reportsOf(h1);
  check("hide で当て直す。何度呼んでも同じ", again.status === 200 && twice.status === 200 && (await view(h1)).removed === "hidden" && rows[3].status === "accepted" && equal(rows[3].result, { by: "admin", v: "hide", ai: "admin" }), rows);
  check("管理者の判定は actions に出ない", !(await pending()).actions.some((a: any) => a.word_id === h1));
  await admin(`words/${h1}/unhide`);
  check("管理の unhide は、管理者が当てた非公開の判定も覆した記録にする", (await view(h1)).removed === null && (await statusesOf(h1)) === "dismissed,dismissed,dismissed,dismissed", await reportsOf(h1));

  const q1 = await publish("rpthide5", "アニメ");
  await flag(q1, { kind: "reading" });
  await flag(q1, { kind: "surface" });
  await review();
  await admin(`words/${q1}/hide`);
  check("管理の非公開は、AI が処理した行を closed にしない", (await statusesOf(q1)) === "accepted,accepted", await statusesOf(q1));
  await admin(`words/${q1}/unhide`);
  rows = await reportsOf(q1);
  check("管理の公開は、AI の非公開を覆した記録にする", rows.every((r) => r.status === "dismissed" && equal(r.result, { by: "admin", v: "keep", ai: "hide" })) && (await view(q1)).removed === null, rows);
  const q2 = await publish("rpthold1", "アニメ");
  await flag(q2, { kind: "reading" });
  await review();
  await admin(`words/${q2}/hide`);
  check("管理の非公開は、検査待ちと保留の行を closed にする", (await statusesOf(q2)) === "closed", await statusesOf(q2));

  const target2 = (await reportsOf(o1))[0].id;
  const catDecide = (action: string) => admin(`reports/${target2}/decide`, { action });
  check("keep で外したカテゴリを戻す", (await catDecide("keep")).status === 200 && (await tagsOf("rptout1")) === sorted("アニメ", "childthing", "ff14", "ゲーム") && (await removedRows("rptout1")) === "", [await tagsOf("rptout1"), await removedRows("rptout1")]);
  check("parent は子だけから外す", (await catDecide("parent")).status === 200 && (await tagsOf("rptout1")) === sorted("アニメ", "childthing", "ゲーム") && (await removedRows("rptout1")) === "ff14", [await tagsOf("rptout1"), await removedRows("rptout1")]);
  check("out は親と兄弟の子からも外す。何度呼んでも同じ", (await catDecide("out")).status === 200 && (await catDecide("out")).status === 200 && (await tagsOf("rptout1")) === "アニメ" && (await removedRows("rptout1")) === sorted("childthing", "ff14", "ゲーム"), [await tagsOf("rptout1"), await removedRows("rptout1")]);
  check("parent に当て直すと、out で外した分は戻る", (await catDecide("parent")).status === 200 && (await tagsOf("rptout1")) === sorted("アニメ", "childthing", "ゲーム"), await tagsOf("rptout1"));
  rows = await reportsOf(o1);
  check("カテゴリの判定の記録", rows[0].status === "accepted" && equal(rows[0].result, { by: "admin", v: "parent", ai: "out" }), rows);
  await catDecide("keep");
  await flag(o1, { kind: "category", tag: "ff14" });
  await review();
  rows = await reportsOf(o1);
  check("管理者が判定したカテゴリへの新しい指摘も held", reportAsks.length === 0 && rows[1].status === "held" && rows[1].result.v === "admin", [reportAsks.length, rows[1]]);

  const m1 = await publish("rpthide6", "アニメ");
  await flag(m1, { kind: "reading" });
  await flag(m1, { kind: "surface" });
  await review();
  const m1Id = (await reportsOf(m1))[0].id;
  check("同じ系統の 2 件を AI が非公開にした", (await statusesOf(m1)) === "accepted,accepted" && (await view(m1)).removed === "hidden", await reportsOf(m1));
  await admin(`reports/${m1Id}/decide`, { action: "keep" });
  await admin(`reports/${m1Id}/decide`, { action: "hide" });
  rows = await reportsOf(m1);
  check(
    "keep の後に hide で当て直すと、系統の指摘がすべて新しい結果になる",
    rows.length === 2 && rows.every((r) => r.status === "accepted" && r.result.by === "admin" && r.result.v === "hide") && (await view(m1)).removed === "hidden",
    rows,
  );

  const w1 = await publish("rptsib1", "ff14", "childthing");
  await flag(w1, { kind: "category", tag: "ff14" });
  await flag(w1, { kind: "category", tag: "childthing" });
  await review();
  rows = await reportsOf(w1);
  check(
    "兄弟の子の一方は parent、もう一方は out で外れる",
    rows.map((r) => `${r.status}:${r.result.v}`).join() === "accepted:parent,accepted:out" && (await tagsOf("rptsib1")) === "" && (await removedRows("rptsib1")) === sorted("childthing", "ff14", "ゲーム"),
    [rows, await removedRows("rptsib1")],
  );
  await admin(`reports/${rows[1].id}/decide`, { action: "keep" });
  rows = await reportsOf(w1);
  check(
    "out を戻しても、別の系統で外れたままの子は戻さない",
    (await tagsOf("rptsib1")) === sorted("childthing", "ゲーム") && (await removedRows("rptsib1")) === "ff14" &&
      rows[0].status === "accepted" && rows[0].result.v === "parent" && rows[0].result.by === "anthropic/test" && rows[1].status === "dismissed" && equal(rows[1].result, { by: "admin", v: "keep", ai: "out" }),
    [rows, await tagsOf("rptsib1"), await removedRows("rptsib1")],
  );
  const w2 = await publish("rptsib2", "ff14", "childthing");
  await flag(w2, { kind: "category", tag: "ff14" });
  await review();
  await admin(`reports/${(await reportsOf(w2))[0].id}/decide`, { action: "keep" });
  check("管理者が残すと決めた子", (await tagsOf("rptsib2")) === sorted("childthing", "ff14", "ゲーム") && (await statusesOf(w2)) === "dismissed", await reportsOf(w2));
  await flag(w2, { kind: "category", tag: "childthing" });
  await review();
  rows = await reportsOf(w2);
  check(
    "外す範囲に管理者が判定した系統があれば、AI の out は当てずに保留",
    reportAsks.length === 1 && rows[1].status === "held" && rows[1].result.v === "admin" && (await tagsOf("rptsib2")) === sorted("childthing", "ff14", "ゲーム") && (await removedRows("rptsib2")) === "",
    [rows, await removedRows("rptsib2")],
  );

  const counts = (await admin("review")).body;
  check("管理の review は指摘の状態も返す", Array.isArray(counts.reports) && counts.reports.length > 0 && counts.reports.every((c: any) => typeof c.status === "string" && typeof c.n === "number"), counts);
} finally {
  await $`taskkill /PID ${server.pid} /T /F`.nothrow().quiet();
  fake.stop(true);
  google.stop();
  await Bun.sleep(2000);
  rmSync(state, { recursive: true, force: true });
}
console.log(`failures=${failures}`);
process.exit(failures ? 1 : 0);
