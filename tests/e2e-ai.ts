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

// Nuntius の代わり。語句に含まれる印で、判定を返す
let mode: "normal" | "limit" | "no-session" | "expired-once" = "normal";
let sessions = 0;
let chats: any[][] = [];
let whileJudging: (() => Promise<unknown>) | undefined;
const CODES = ["hold", "reading", "pos", "private", "offensive"];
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
    if (mode === "limit") return new Response("", { status: 429 });
    if (mode === "expired-once") {
      mode = "normal";
      return new Response("", { status: 401 });
    }
    const data = body.messages[0].content.split("<data>{")[1].replace(/<\/data>$/, "");
    const { items } = JSON.parse(`{${data}`);
    chats.push(items);
    await whileJudging?.();
    const text = items.some((i: any) => i.surface.includes("broken"))
      ? "判定できません"
      : items
          .slice(0, items.some((i: any) => i.surface.startsWith("partial")) && items.length > 1 ? 1 : items.length)
          .map((i: any) => `${i.n} ${CODES.find((c) => i.surface.startsWith(c)) ?? "ok"}`).join("\n");
    return Response.json({ text, stopReason: "end_turn" }, { headers: { "x-hikyaku-model": "anthropic/test" } });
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
let session = "";
let termsVersion = "";
const submit = async (...surfaces: string[]) => {
  const sent = await post(
    "/api/site/submissions",
    {
      words: surfaces.map((surface) => ({ reading: "テスト", surface, pos: "noun", tags: ["ためし"] })),
      terms_version: termsVersion,
      turnstile_token: "XXXX.DUMMY.TOKEN.XXXX",
    },
    { Cookie: session },
  );
  if (sent.status !== 201) throw new Error(`投稿に失敗: ${sent.status} ${JSON.stringify(sent.body)}`);
  return sent.body as { batch_id: string };
};
const items = async (batch: string) => ((await (await fetch(`${base}/api/v1/submissions/${batch}`)).json()) as any).items;
const rowsOf = async (batch: string) =>
  JSON.parse(
    (await d1("execute", "verbivium", "--json", "--command", `SELECT status, reject_code, check_result FROM submissions WHERE batch_id = '${batch.replace(/[^0-9a-f]/g, "")}' ORDER BY idx`)).stdout.toString(),
  )[0].results as { status: string; reject_code: string | null; check_result: string | null }[];
const cron = async (expression: string) => {
  chats = [];
  sessions = 0;
  await fetch(`${base}/cdn-cgi/handler/scheduled?cron=${encodeURIComponent(expression)}`);
};
const review = async () => {
  chats = [];
  sessions = 0;
  await post("/api/site/admin/review", {}, { Authorization: "Bearer local-development-only-admin-token-0001" });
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
  const ran = await post("/api/site/admin/review", {}, { Authorization: "Bearer local-development-only-admin-token-0001" });
  check("手動の検査で判定する", ran.status === 200 && (await items(manual.batch_id))[0].status === "accepted", ran);

  const all = await submit("okword", "holdword", "readingword", "posword", "privateword", "offensiveword");
  await review();
  const judged = await items(all.batch_id);
  check("受け入れ・保留・却下", judged.map((i: any) => `${i.status}:${i.code ?? ""}`).join() === "accepted:,queued:,rejected:invalid_reading,rejected:invalid_pos,rejected:personal_info,rejected:inappropriate", judged);
  const stored = await rowsOf(all.batch_id);
  check("保留は held で理由を持たない", stored[1].status === "held" && stored[1].reject_code === null, stored);
  check("判定役の記録", stored[0].check_result === '{"by":"anthropic/test","v":"ok"}', stored);
  check("DB の id や投稿元は送らない", Object.keys(chats[0][0]).sort().join() === "n,pos,reading,surface,tags", chats[0][0]);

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

  const due = await submit("dueword");
  const dueStatus = async () => (await items(due.batch_id))[0].status;
  await cron("*/15 * * * *");
  check("月曜を過ぎるまで定期の検査は待つ", chats.length === 0 && (await dueStatus()) === "queued", chats.length);
  await cron("0 0 * * MON");
  check("週次の掃除は尋ねない", chats.length === 0 && (await dueStatus()) === "queued", chats.length);
  await d1("execute", "verbivium", "--command", `UPDATE submissions SET created_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-8 days') WHERE batch_id = '${due.batch_id.replace(/[^0-9a-f]/g, "")}'`);
  await cron("*/15 * * * *");
  check("月曜より前の投稿は定期で検査する", chats.length === 1 && (await dueStatus()) === "accepted", [chats.length, await dueStatus()]);

  const stuck = await submit("brokenlater");
  await d1("execute", "verbivium", "--command", `UPDATE submissions SET created_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-8 days') WHERE batch_id = '${stuck.batch_id.replace(/[^0-9a-f]/g, "")}'`);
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
