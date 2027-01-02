import { copyToClipboard, h, link } from "./dom";

const BASE = "https://verbivium.com/api/v1";

function code(text: string, label: string): HTMLElement {
  const status = h("p", { class: "help", role: "status" });
  const host = h("div");
  const button = h(
    "button",
    {
      type: "button",
      class: "button small",
      onclick: async () => {
        status.textContent = (await copyToClipboard(text, host)) ? "コピーしました" : "";
      },
    },
    "コピーする",
  );
  button.setAttribute("aria-label", `${label}をコピーする`);
  const pre = h("pre", { class: "code", tabIndex: 0 }, h("code", {}, text));
  pre.setAttribute("role", "group");
  pre.setAttribute("aria-label", label);
  return h("div", { class: "code-block" }, pre, h("div", { class: "row" }, button, status), host);
}

function env(title: string, open: boolean, ...body: (Node | string)[]): HTMLElement {
  const details = h("details", { class: "env", open }, h("summary", {}, title), ...body);
  return details;
}

const p = (...children: (Node | string)[]) => h("p", {}, ...children);
const c = (text: string) => h("code", {}, text);

const CURL = `# 1. カテゴリを探す（slug は応答の items[].slug）
curl -G "${BASE}/tags" --data-urlencode "q=医学" --data-urlencode "limit=5"

# 2. 最新の版のファイル一覧を見る（-L で版の番号の URL へ移る）
curl -L "${BASE}/tags/%E5%8C%BB%E5%AD%A6/releases/latest?group=open"

# 3. 応答の files[].url からダウンロードする
curl -LO "https://files.verbivium.com/..."`;

const POWERSHELL = `$base = "${BASE}"
$tags = Invoke-RestMethod "$base/tags?q=$([uri]::EscapeDataString('医学'))&limit=5"
$slug = [uri]::EscapeDataString($tags.items[0].slug)
$release = Invoke-RestMethod "$base/tags/$slug/releases/latest?group=open"
$file = $release.files | Where-Object format -eq "microsoft-ime" | Select-Object -First 1
Invoke-WebRequest $file.url -OutFile "verbivium.zip"`;

const JAVASCRIPT = `const base = "${BASE}";
const get = async (path) => {
  const response = await fetch(base + path, {
    // アプリの名前と連絡先を入れる（Chrome のページからは送られない）
    headers: { "User-Agent": "my-app/1.0 (https://example.com)" },
  });
  if (!response.ok) throw new Error(\`\${response.status} \${await response.text()}\`);
  return response.json();
};

const { items } = await get(\`/tags?q=\${encodeURIComponent("医学")}&limit=5\`);
const slug = encodeURIComponent(items[0].slug);
const release = await get(\`/tags/\${slug}/releases/latest?group=open\`);
for (const file of release.files) console.log(file.format, file.url);`;

const PYTHON = `import json
import urllib.parse
import urllib.request

BASE = "${BASE}"

def get(path):
    request = urllib.request.Request(
        BASE + path, headers={"User-Agent": "my-app/1.0 (https://example.com)"}
    )
    with urllib.request.urlopen(request) as response:
        return json.load(response)

tags = get("/tags?" + urllib.parse.urlencode({"q": "医学", "limit": 5}))
slug = urllib.parse.quote(tags["items"][0]["slug"], safe="")
release = get(f"/tags/{slug}/releases/latest?group=open")
for file in release["files"]:
    print(file["format"], file["url"])`;

const CLAUDE_CODE = "claude mcp add verbivium-fetch -- uvx mcp-server-fetch";

const MCP_SERVERS = `{
  "mcpServers": {
    "fetch": {
      "command": "uvx",
      "args": ["mcp-server-fetch"]
    }
  }
}`;

const VS_CODE = `{
  "servers": {
    "fetch": {
      "type": "stdio",
      "command": "uvx",
      "args": ["mcp-server-fetch"]
    }
  }
}`;

const CODEX = `[mcp_servers.fetch]
command = "uvx"
args = ["mcp-server-fetch"]`;

const PROMPT = `${BASE}/tags?q=医学 を取得して、いちばん語数の多いカテゴリの最新の版から、Microsoft IME 用の ZIP の URL を教えてください。`;

const ENDPOINTS: [path: string, text: string][] = [
  ["GET /meta", "形式（format）、まとまり（group）、品詞（pos）、規約の版と URL"],
  ["GET /tags?q=&parent=&sort=&cursor=&limit=", "カテゴリの検索と一覧。q は名前か slug の部分一致、parent は親の slug（その子だけを返す）で、sort=words なら語数の多い順"],
  ["GET /tags/{slug}", "カテゴリの情報、最新の版、まとまりごとの語数、親と子"],
  ["GET /tags/{slug}/releases", "版の一覧"],
  ["GET /tags/{slug}/releases/{番号|latest}?group=", "1 つの版の、1 つのまとまりのファイル（format ごとの ZIP の URL、サイズ、sha256）と出典。すべての語を書き出せない format は word_count が 0 になり、excluded に理由が入る"],
  ["GET /tags/{slug}/words?group=&q=&offset=&cursor=&limit=", "いまの語の一覧と検索。見るためのもので、版より新しいことがある"],
  ["GET /words/{id}", "語の詳細、属するカテゴリ、出典"],
  ["GET /sources、GET /sources/{id}", "出典とライセンス"],
  ["GET /submissions/{batch_id}", "投稿の状態"],
];

export function developers(view: HTMLElement) {
  view.append(
    h("h1", {}, "API の使い方"),
    p("Verbivium の辞書は、HTTPS で読み取れます。", h("strong", {}, "API キーは要りません。"), "登録も、ログインも要りません。"),
    h(
      "nav",
      { "aria-label": "目次" },
      ...(
        [
          ["基本", "basics"],
          ["試してみる", "try"],
          ["環境ごとの呼び方", "envs"],
          ["AI アシスタントから使う", "mcp"],
          ["API の一覧", "list"],
          ["鍵が要るもの", "keys"],
        ] as const
      ).map(([text, id]) => link(`#${id}`, text, "button small")),
    ),

    h("h2", { id: "basics", tabIndex: -1 }, "基本"),
    h(
      "ul",
      {},
      h("li", {}, "基点は ", c(BASE), " です。応答は UTF-8 の JSON で、項目名は snake_case、日時は UTC です。"),
      h("li", {}, "読み取りは認証なしです。キーやトークンは付けません。どのサイトのブラウザーからでも呼べます（CORS は全許可）。"),
      h("li", {}, "回数の制限は、同じ接続元から 1 分に 300 回までです。超えると 429 と ", c("Retry-After"), " を返すので、その秒数を待ってください。"),
      h("li", {}, "応答は 5 分キャッシュされます（語の一覧は 1 分）。同じ内容を何度も取り直さず、", c("ETag"), " を使ってください。ヘッダーだけが要るときは HEAD で呼べます。"),
      h("li", {}, "作ったアプリやツールの名前・版・連絡先の URL を、", c("User-Agent"), " に入れてください（必須ではありません）。"),
      h("li", {}, "一覧は ", c('{"items": [...], "next_cursor": "..."}'), " の形です。", c("next_cursor"), " を ", c("cursor"), " に渡すと続きを読めます。", c("null"), " なら最後です。"),
      h("li", {}, "slug は URL エンコードして使います。たとえば「医学」は ", c("%E5%8C%BB%E5%AD%A6"), " です。"),
      h("li", {}, "v1 の変更は追加だけです。知らない項目や、知らない format・pos の値は、読み飛ばすように作ってください。"),
      h("li", {}, "語のライセンスは、まとまり（group）ごとに違います。", c("open"), "（CC0 など）、", c("by-sa"), "、", c("odbl"), "、", c("gpl"), " のうち、省略すると ", c("open"), " です。使うときは、ZIP に入っている LICENSE.txt と SOURCES.txt に従ってください。"),
    ),

    h("h2", { id: "try", tabIndex: -1 }, "試してみる"),
    p("カテゴリを探し、最新の版のファイルを選んで、ダウンロードします。"),
    code(CURL, "curl の例"),
    p(c("releases/latest"), " は、版の番号の URL へ 302 で移ります。移動をたどる設定（curl は ", c("-L"), "）にしてください。"),
    p("ファイルの形式（format）は ", c("json"), "・", c("microsoft-ime"), "・", c("google"), "・", c("atok"), " です。10 万語を超えると、ファイルが ", c("part"), " で分かれます。"),

    h("h2", { id: "envs", tabIndex: -1 }, "環境ごとの呼び方"),
    p("どれも同じことをしています。使う環境のものを選んでください。"),
    env("curl（macOS・Linux・Windows 共通）", true, p("上の「試してみる」のとおりです。Windows の PowerShell で Windows PowerShell 5.1 を使うときは、", c("curl"), " が別のコマンドの別名のため、", c("curl.exe"), " と書いてください。")),
    env("PowerShell", false, p("Windows PowerShell 5.1 と PowerShell 7 のどちらでも動きます。"), code(POWERSHELL, "PowerShell の例")),
    env("JavaScript（ブラウザー・Node.js・Bun・Deno）", false, p("標準の ", c("fetch"), " だけで動きます。ブラウザーのページからも直接呼べます。"), code(JAVASCRIPT, "JavaScript の例")),
    env("Python", false, p("標準のライブラリだけで動きます。"), code(PYTHON, "Python の例")),

    h("h2", { id: "mcp", tabIndex: -1 }, "AI アシスタントから使う（MCP）"),
    p(
      "Verbivium 専用の MCP サーバーはありません。API が認証なしの HTTPS だけなので、URL を取りに行く汎用の ",
      h("a", { href: "https://github.com/modelcontextprotocol/servers/tree/main/src/fetch", target: "_blank", rel: "noopener" }, "fetch サーバー（mcp-server-fetch）"),
      " を登録すれば、AI がこの API を呼べます。",
    ),
    h(
      "ul",
      {},
      h("li", {}, "最初に ", h("a", { href: "https://docs.astral.sh/uv/", target: "_blank", rel: "noopener" }, "uv"), " を入れてください。下の設定は、どれも ", c("uvx mcp-server-fetch"), " を起動します。"),
      h("li", {}, "登録すると、AI に ", c("fetch"), " のツールが増えます。引数は ", c("url"), " で、長い応答は ", c("max_length"), " と ", c("start_index"), " で分けて読みます。JSON は、そのまま返ります。"),
      h("li", {}, "AI に頼むときは、API の URL を書いてください。AI が URL を作るより確実です。"),
    ),
    code(PROMPT, "AI への頼み方の例"),
    env("Claude Code", true, p("ターミナルで、次のコマンドを実行します。"), code(CLAUDE_CODE, "Claude Code の登録コマンド")),
    env(
      "Claude Desktop",
      false,
      p("設定の「開発者」から設定ファイル（", c("claude_desktop_config.json"), "）を開き、次を足して、再起動します。すでに ", c("mcpServers"), " があるときは、中に ", c("fetch"), " だけを足します。"),
      code(MCP_SERVERS, "Claude Desktop の設定"),
    ),
    env("Cursor", false, p(c("~/.cursor/mcp.json"), "（そのプロジェクトだけなら ", c(".cursor/mcp.json"), "）に、同じ形で書きます。"), code(MCP_SERVERS, "Cursor の設定")),
    env("VS Code（GitHub Copilot）", false, p("ワークスペースの ", c(".vscode/mcp.json"), " に書きます。キーの名前が ", c("servers"), " になります。"), code(VS_CODE, "VS Code の設定")),
    env("Codex CLI", false, p(c("~/.codex/config.toml"), " に足します。"), code(CODEX, "Codex CLI の設定")),
    env(
      "ツールのゲートウェイ（Toolport など）",
      false,
      p("複数の MCP サーバーを 1 つにまとめるツールでは、上と同じサーバーを、ゲートウェイの側に登録します。AI のアプリには、ゲートウェイだけを登録しておけば足ります。"),
      h(
        "ul",
        {},
        h("li", {}, "種類は、標準入出力（stdio）で起動するサーバー。"),
        h("li", {}, "コマンドは ", c("uvx"), "、引数は ", c("mcp-server-fetch"), "。"),
        h("li", {}, "ゲートウェイが設定ファイルを読む形式のときは、上の ", c("mcpServers"), " の中身をそのまま使えます。登録の操作は、そのツールの説明に従ってください。"),
      ),
    ),
    env(
      "uv を使えないとき",
      false,
      p("pip で入れても同じです。", c("pip install mcp-server-fetch"), " のあと、コマンドを ", c("python"), "、引数を ", c('["-m", "mcp_server_fetch"]'), " にします。"),
    ),

    h("h2", { id: "list", tabIndex: -1 }, "API の一覧"),
    h(
      "ul",
      { class: "api-list" },
      ENDPOINTS.map(([path, text]) => h("li", {}, c(path), h("br"), text)),
    ),
    p("エラーは ", c("application/problem+json"), " で返り、", c("code"), " に機械が読むための値が入ります（", c("invalid_request"), "・", c("not_found"), "・", c("rate_limited"), " など）。"),

    h("h2", { id: "keys", tabIndex: -1 }, "鍵が要るもの"),
    h(
      "ul",
      {},
      h("li", {}, "読み取りには、鍵はありません。"),
      h("li", {}, "ログインせずに登録した語の取り下げだけは、登録のときに一度だけ表示した「取り下げ用の鍵」を ", c("Authorization: Bearer <鍵>"), " で送ります。API キーとは別のもので、ログインして登録した語は、「登録した単語」の画面から取り下げます。"),
      h("li", {}, "語の投稿は、API では受け付けません。アプリからは、投稿用の URL（", c("https://verbivium.com/submit#v=1&data=..."), "）でこのサイトの登録画面を開いてもらい、本人が内容を確かめて送ります。"),
    ),
    p(link("/", "辞書を探す"), " ", link("/terms", "利用規約", "button small")),
  );
}
