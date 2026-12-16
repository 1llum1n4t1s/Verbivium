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
for (const file of ["index.html", "style.css", "_headers"]) {
  await Bun.write(join(dist, file), Bun.file(join(import.meta.dir, file)));
}
await Bun.write(join(dist, "parser.wasm"), Bun.file(join(root, "target/wasm32-unknown-unknown/release/verbivium_web.wasm")));
