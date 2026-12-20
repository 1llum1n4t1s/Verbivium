// 月曜を待たずに、本番の待ちの投稿を今すぐ検査する。1 回で扱う語数に限りがあるので、待ちが 0 になるか減らなくなるまで繰り返す。
// 管理用の鍵は secrets.json から読み、画面に出さない。
const raw = await Bun.file("D:/Dev/Secret/secrets.json").text();
const token = JSON.parse(raw.replace(/^\uFEFF/, "")).verbivium.admin_token;
let before = Infinity;
for (let run = 1; ; run++) {
  const response = await fetch("https://verbivium.com/api/site/admin/review", {
    method: "POST",
    timeout: false, // 検査は数分かかる
    headers: { Authorization: `Bearer ${token}` },
  });
  const body = await response.text();
  if (!response.ok) {
    console.error(response.status, body);
    process.exit(1);
  }
  const answer = JSON.parse(body) as { submissions: { status: string; n: number }[]; reports?: { status: string; n: number }[] };
  const show = (counts: { status: string; n: number }[]) => counts.map(({ status, n }) => `${status}=${n}`).join(" ");
  const open = (counts: { status: string; n: number }[]) => counts.find(({ status }) => status === "queued" || status === "open")?.n ?? 0;
  console.log(`${run} 回目: 投稿 ${show(answer.submissions)} / 指摘 ${show(answer.reports ?? [])}`);
  // 待ちは、検査待ちの投稿と、判定待ち（open）の指摘の合計
  const waiting = open(answer.submissions) + open(answer.reports ?? []);
  if (waiting === 0 || waiting >= before) break;
  before = waiting;
}
