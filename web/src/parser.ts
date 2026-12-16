// Rust の解析部（WebAssembly）の呼び出し。ファイルはサーバーへ送らない。

export interface ParsedFile {
  words: { reading: string; surface: string; pos: string }[];
  duplicates: number;
  excluded: Record<string, number>;
  error?: string;
}

interface Exports {
  memory: WebAssembly.Memory;
  alloc: (length: number) => number;
  free: (pointer: number, length: number) => void;
  parse: (pointer: number, length: number) => number;
}

const MAX_FILE = 16 * 1024 * 1024;

export async function parseFile(file: File): Promise<ParsedFile> {
  if (file.size > MAX_FILE) throw new Error("ファイルは 16 MB までです");
  const { instance } = await WebAssembly.instantiateStreaming(fetch("/parser.wasm"));
  const wasm = instance.exports as unknown as Exports;
  const bytes = new Uint8Array(await file.arrayBuffer());
  const input = wasm.alloc(bytes.length);
  // alloc でメモリが広がることがあるので、そのたびに view を作り直す
  new Uint8Array(wasm.memory.buffer, input, bytes.length).set(bytes);
  const output = wasm.parse(input, bytes.length);
  const length = new DataView(wasm.memory.buffer).getUint32(output, true);
  const json = new TextDecoder().decode(new Uint8Array(wasm.memory.buffer, output + 4, length));
  wasm.free(input, bytes.length);
  wasm.free(output, length + 4);
  const parsed = JSON.parse(json) as ParsedFile;
  if (parsed.error) throw new Error(parsed.error);
  return parsed;
}
