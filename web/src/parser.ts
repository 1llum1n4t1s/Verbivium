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

export class ParserUnavailable extends Error {
  constructor() {
    super("読み込みに使うプログラムを取得できませんでした。通信を確かめて、もう一度ファイルを選んでください");
  }
}

const MAX_FILE = 16 * 1024 * 1024;

export async function parseFile(file: File): Promise<ParsedFile> {
  if (file.size > MAX_FILE) throw new Error("ファイルは 16 MB までです");
  const { instance } = await WebAssembly.instantiateStreaming(fetch("/parser.wasm")).catch(() => {
    throw new ParserUnavailable();
  });
  const wasm = instance.exports as unknown as Exports;
  const bytes = new Uint8Array(
    await file.arrayBuffer().catch(() => {
      throw new Error("中身を読み取れませんでした");
    }),
  );
  const input = wasm.alloc(bytes.length);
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
