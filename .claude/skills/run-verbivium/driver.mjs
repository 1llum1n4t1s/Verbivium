// Verbivium を使い捨てのローカル D1・R2 と架空の秘密値で起動し、操作する。
// 使い方（リポジトリ直下で）: node .claude/skills/run-verbivium/driver.mjs [smoke | e2e | serve]
import { execFileSync, spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

// --prebuilt: worker-build を流さず、crates/worker/build の出力をそのまま使う。
const PREBUILT = process.argv.includes("--prebuilt");
const [command = "smoke"] = process.argv.slice(2).filter((arg) => arg !== "--prebuilt");
if (!["smoke", "e2e", "serve"].includes(command)) throw new Error(`不明なコマンド: ${command}`);
const ROOT = process.cwd();
const OUT = resolve(process.env.VB_OUT ?? join(tmpdir(), "verbivium-run"));
// tests/e2e.ts が 8799 を前提にしている。
const PORT = 8799;
const BASE = `http://127.0.0.1:${PORT}`;
const DATA = join(ROOT, "data/jp-post/import-13.sql");
const WRANGLER = join(ROOT, "node_modules/wrangler/bin/wrangler.js");
const ENV = { ...process.env, CI: "1", WRANGLER_SEND_METRICS: "false" };

// 設定と .dev.vars を作業フォルダーに作る。リポジトリの .dev.vars と .wrangler/state は読まない。
function writeConfig(work) {
	const path = (relative) => join(ROOT, relative).replaceAll("\\", "/");
	const toml = readFileSync(join(ROOT, "wrangler.toml"), "utf8")
		.replace(/^routes = .*$/m, "")
		.replace(/^main = .*$/m, `main = "${path("crates/worker/build/index.js")}"`)
		.replace(/^cwd = .*$/m, `cwd = "${path("crates/worker")}"`)
		.replace(/^directory = .*$/m, `directory = "${path("web/dist")}"`)
		.replace(/^migrations_dir = .*$/m, `migrations_dir = "${path("migrations")}"`)
		.replace(/^FILES_BASE_URL = .*$/m, `FILES_BASE_URL = "/files"`)
		.replace(/^AI_CHECK = .*$/m, `AI_CHECK = "accept"`)
		.replace(/^NUNTIUS_BASE_URL = .*$/m, `NUNTIUS_BASE_URL = "http://127.0.0.1:9"`)
		// Cloudflare が公開している Turnstile のテスト用の鍵。
		.replace(/^TURNSTILE_SITE_KEY = .*$/m, `TURNSTILE_SITE_KEY = "1x00000000000000000000AA"`);
	writeFileSync(join(work, "wrangler.toml"), PREBUILT ? toml.replace(/^\[build\][^[]*/m, "") : toml);
	writeFileSync(
		join(work, ".dev.vars"),
		["TURNSTILE_SECRET=1x0000000000000000000000000000000AA", `IP_HASH_KEY=${randomUUID()}`, "ADMIN_TOKEN=local-development-only-admin-token-0001", ""].join("\n"),
	);
}

async function waitFor(label, check, timeout = 60_000) {
	const end = Date.now() + timeout;
	while (Date.now() < end) {
		const value = await check().catch(() => null);
		if (value) return value;
		await sleep(250);
	}
	throw new Error(`時間切れ: ${label}`);
}

// 起動した PID とその子だけを止める。
function killTree(child) {
	if (!child?.pid || child.exitCode !== null) return;
	try {
		if (process.platform === "win32") execFileSync("taskkill", ["/T", "/F", "/PID", String(child.pid)], { stdio: "ignore" });
		else process.kill(-child.pid, "SIGTERM");
	} catch {}
}

function wrangler(args) {
	execFileSync(process.execPath, [WRANGLER, ...args], { cwd: ROOT, env: ENV, stdio: "pipe" });
}

async function startServer(work, state, log) {
	if (await fetch(BASE, { signal: AbortSignal.timeout(2000) }).catch(() => null)) throw new Error(`ポート ${PORT} は使用中です`);
	const config = ["--config", join(work, "wrangler.toml"), "--persist-to", state];
	wrangler(["d1", "migrations", "apply", "verbivium", "--local", ...config]);
	wrangler(["d1", "execute", "verbivium", "--local", "--file", DATA, ...config]);
	const fd = openSync(log, "w");
	const args = [WRANGLER, "dev", "--local", "--ip", "127.0.0.1", "--port", String(PORT), "--local-upstream", `127.0.0.1:${PORT}`, "--inspector-port", "0", ...config];
	// ログイン先は tests/fake-google.ts（e2e の中で立つ）。
	for (const value of ["GOOGLE_CLIENT_ID:test-client", "GOOGLE_CLIENT_SECRET:test-secret", "AUTH_TEST_BASE:http://127.0.0.1:8796"]) args.push("--var", value);
	const server = spawn(process.execPath, args, { cwd: ROOT, env: ENV, stdio: ["ignore", fd, fd], detached: process.platform !== "win32" });
	try {
		// 初回は worker-build（Rust のビルド）が走る。
		await waitFor(
			"開発サーバー",
			async () => {
				if (server.exitCode !== null) throw new Error("終了");
				return (await fetch(`${BASE}/api/v1/meta`, { signal: AbortSignal.timeout(10_000) })).ok;
			},
			420_000,
		);
	} catch (error) {
		killTree(server);
		console.error(readFileSync(log, "utf8").slice(-3000));
		throw error;
	}
	console.log(`server: ${BASE} (pid ${server.pid})`);
	return server;
}

function findChrome() {
	const found = [
		process.env.CHROME_PATH,
		...[process.env.ProgramFiles, process.env["ProgramFiles(x86)"], process.env.LOCALAPPDATA].map(
			(dir) => dir && join(dir, "Google/Chrome/Application/chrome.exe"),
		),
	].find((path) => path && existsSync(path));
	if (!found) throw new Error("Chrome が見つかりません。CHROME_PATH を指定してください");
	return found;
}

async function startChrome(profile) {
	mkdirSync(profile, { recursive: true });
	// Windows アカウントのロックを避けるため、起動前に必ず書く。
	writeFileSync(
		join(profile, "Local State"),
		JSON.stringify({ password_manager: { os_password_blank: false, os_password_last_changed: "9223372036854775000" } }),
	);
	const chrome = spawn(
		findChrome(),
		["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check", "about:blank"],
		{ stdio: "ignore" },
	);
	try {
		const port = await waitFor("Chrome", async () => readFileSync(join(profile, "DevToolsActivePort"), "utf8").split("\n")[0]);
		const page = await waitFor("タブ", async () =>
			(await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.type === "page"),
		);
		const socket = new WebSocket(page.webSocketDebuggerUrl);
		await new Promise((ok, ng) => ((socket.onopen = ok), (socket.onerror = ng)));
		const pending = new Map();
		let id = 0;
		socket.onmessage = ({ data }) => {
			const message = JSON.parse(data);
			pending.get(message.id)?.(message);
		};
		const send = (method, params = {}) =>
			new Promise((ok, ng) => {
				pending.set(++id, (m) => (m.error ? ng(new Error(m.error.message)) : ok(m.result)));
				socket.send(JSON.stringify({ id, method, params }));
			});
		return { chrome, send, socket };
	} catch (error) {
		killTree(chrome);
		throw error;
	}
}

function pageTools(send) {
	const evaluate = async (expression) =>
		(await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result.value;
	const ready = (expression) => waitFor(expression, () => evaluate(expression));
	return {
		evaluate,
		ready,
		async open(path) {
			await send("Page.navigate", { url: BASE + path });
		},
		async shot(name) {
			await sleep(500);
			const file = join(OUT, `${name}.png`);
			writeFileSync(file, Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64"));
			console.log(`screenshot: ${file}`);
		},
	};
}

async function smoke(page) {
	await page.open("/");
	await page.ready(`!!document.querySelector('a[href^="/tags/"]')`);
	await page.shot("1-home");
	await page.evaluate(`document.querySelector('a[href^="/tags/"]').click()`);
	const input = `[...document.querySelectorAll('search input[type="search"]')].find((i) => i.closest("form").textContent.includes("よみか単語で探す"))`;
	await page.ready(`!!(${input}) && !!document.querySelector(".word")`);
	await page.evaluate(`(() => { const i = ${input}; i.value = "しんじゅく"; i.form.requestSubmit(); })()`);
	await page.ready(`document.querySelector(".word .text")?.textContent.includes("しんじゅく")`);
	console.log(`検索の先頭: ${await page.evaluate(`document.querySelector(".word .text").textContent`)}`);
	await page.evaluate(`(${input}).scrollIntoView()`);
	await page.shot("2-search");
}

async function main() {
	if (!existsSync(join(ROOT, "wrangler.toml"))) throw new Error("リポジトリ直下で実行してください");
	if (!existsSync(join(ROOT, "web/dist/index.html"))) throw new Error("先に bun run build を実行してください");
	if (!existsSync(DATA)) throw new Error("data/jp-post/import-13.sql がありません（README の「郵便番号の取込」で作る）");
	if (PREBUILT && !existsSync(join(ROOT, "crates/worker/build/index.js"))) throw new Error("crates/worker/build がありません（--prebuilt を外してビルドする）");
	mkdirSync(OUT, { recursive: true });
	const work = mkdtempSync(join(OUT, "work-"));
	const state = join(work, "state");
	let server;
	let browser;
	try {
		writeConfig(work);
		server = await startServer(work, state, join(OUT, "server.log"));
		if (command === "serve") {
			console.log(`状態置き場: ${state}`);
			console.log("停止は Ctrl+C、または上の pid をプロセスツリーごと終了");
			await new Promise((done) => {
				process.once("SIGINT", done);
				server.once("exit", done);
			});
		} else if (command === "e2e") {
			execFileSync("bun", ["--no-env-file", "tests/e2e.ts"], { cwd: ROOT, env: { ...ENV, E2E_STATE: state }, stdio: "inherit" });
		} else {
			// 定期実行を呼んで、取り込んだ語の版（配布ファイル）を作る。
			await fetch(`${BASE}/cdn-cgi/handler/scheduled?cron=${encodeURIComponent("*/5 * * * *")}`);
			browser = await startChrome(join(work, "profile"));
			await browser.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
			await smoke(pageTools(browser.send));
			console.log("OK");
		}
	} finally {
		if (browser) {
			await browser.send("Browser.close").catch(() => {});
			browser.socket.close();
			await sleep(1000);
			killTree(browser.chrome);
		}
		killTree(server);
		await sleep(1000);
		rmSync(work, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
	}
}

main().catch((error) => {
	console.error(error.stderr?.toString() || error.message);
	process.exitCode = 1;
});
