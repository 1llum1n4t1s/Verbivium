//! ブラウザー内で辞書ファイルを解析する WebAssembly。ファイルはサーバーへ送らない。
//!
//! `alloc` で確保した領域へファイルを書き、`parse` を呼ぶ。戻り値は
//! 「長さ 4 バイト（LE）+ JSON」の領域の先頭で、読み終えたら `free` する。

use std::alloc::{Layout, alloc as allocate, dealloc};

use verbivium_core::formats;

fn layout(length: usize) -> Layout {
    Layout::from_size_align(length.max(1), 1).expect("長さが大きすぎます")
}

#[unsafe(no_mangle)]
pub extern "C" fn alloc(length: usize) -> *mut u8 {
    // SAFETY: layout の大きさは 1 以上
    unsafe { allocate(layout(length)) }
}

/// # Safety
/// `pointer` は `alloc` か `parse` が返した領域で、`length` はその大きさ。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn free(pointer: *mut u8, length: usize) {
    unsafe { dealloc(pointer, layout(length)) }
}

fn parsed_json(bytes: &[u8]) -> Vec<u8> {
    let json = match formats::decode(bytes) {
        Some(text) => serde_json::to_vec(&formats::parse(&text)),
        None => serde_json::to_vec(&serde_json::json!({
            "error": "文字コードを判別できませんでした。UTF-8・UTF-16（BOM 付き）・Shift_JIS のファイルを選んでください"
        })),
    };
    let json = json.expect("解析結果は JSON にできる");
    [&(json.len() as u32).to_le_bytes()[..], &json].concat()
}

/// # Safety
/// `pointer` は `alloc(length)` で確保し、`length` バイトを書き込んだ領域。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn parse(pointer: *const u8, length: usize) -> *mut u8 {
    let bytes = unsafe { std::slice::from_raw_parts(pointer, length) };
    Box::leak(parsed_json(bytes).into_boxed_slice()).as_mut_ptr()
}
