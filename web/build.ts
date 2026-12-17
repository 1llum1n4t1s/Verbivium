// web/dist を作る。解析部の WebAssembly も一緒に置く。
import { $ } from "bun";
import { rmSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const dist = join(import.meta.dir, "dist");

await $`cargo build -p verbivium-web --target wasm32-unknown-unknown --release`.cwd(root);
rmSync(dist, { recursive: true, force: true });
const built = await Bun.build({ entrypoints: [join(import.meta.dir, "src/main.ts")], outdir: dist, minify: true });
if (!built.success) throw new AggregateError(built.logs, "bundle failed");
for (const file of ["index.html", "style.css", "_headers", "favicon.svg", "google-g.svg", "robots.txt"]) {
  await Bun.write(join(dist, file), Bun.file(join(import.meta.dir, file)));
}
// 書体は自分のサイトから配る（CSP を広げず、外部へ閲覧者の情報を送らない）
const font = join(root, "node_modules/@fontsource/ibm-plex-sans-jp");
const faces = await Promise.all([400, 500].map((weight) => Bun.file(join(font, `${weight}.css`)).text()));
const css = faces.join("\n").replace(/, url\([^)]*\.woff\) format\('woff'\)/g, "").replaceAll("./files/", "/fonts/");
for (const [, file] of css.matchAll(/\/fonts\/([^)]+\.woff2)/g)) {
  await Bun.write(join(dist, "fonts", file!), Bun.file(join(font, "files", file!)));
}
await Bun.write(join(dist, "fonts.css"), css);
await Bun.write(join(dist, "fonts/LICENSE.txt"), Bun.file(join(font, "LICENSE")));
await Bun.write(join(dist, "parser.wasm"), Bun.file(join(root, "target/wasm32-unknown-unknown/release/verbivium_web.wasm")));
