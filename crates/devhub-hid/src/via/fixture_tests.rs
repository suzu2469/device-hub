//! 合成フィクスチャ (`fixtures/nuphy-air60-v2/`) との照合。
//!
//! **実機の記録ではない**: 偽キーボード (`fake.rs`、QMK の VIA 応答規則で作ったもの) に
//! 実際の `Link` から要求を送り、その要求と応答を保存したもの。フレームの形 (コマンド id・
//! 宛先・値の位置) が変わったらここで落ちる。実機で記録したら `*.req.bin` と並べて
//! `hw_*.bin` として足し、同じ形かを確かめる。
//!
//! 作り直し: `DEVHUB_WRITE_FIXTURES=1 cargo test -p devhub-hid via::fixture_tests`

use super::fake::FakeVia;
use super::link::{kbval, rgb, Link, Report};
use std::path::PathBuf;

type Op = fn(&mut Link<FakeVia>);

/// (フィクスチャ名, 送る操作)。名前の一覧と意味は fixtures/nuphy-air60-v2/README.md。
const CASES: &[(&str, Op)] = &[
    ("protocol_version", |l| {
        l.protocol_version().unwrap();
    }),
    ("firmware_version", |l| {
        l.keyboard_value(kbval::FIRMWARE_VERSION).unwrap();
    }),
    ("keycodes_version_unhandled", |l| {
        l.keyboard_value(kbval::KEYCODES_VERSION).unwrap_err();
    }),
    ("layer_count", |l| {
        l.layer_count().unwrap();
    }),
    ("keymap_chunk0", |l| {
        l.keymap_buffer(28).unwrap();
    }),
    ("rgb_get_effect", |l| {
        l.custom_value(rgb::CHANNEL, rgb::EFFECT, 1).unwrap();
    }),
    ("rgb_get_color", |l| {
        l.custom_value(rgb::CHANNEL, rgb::COLOR, 2).unwrap();
    }),
    ("rgb_set_effect_30", |l| {
        l.set_custom_value(rgb::CHANNEL, rgb::EFFECT, &[30])
            .unwrap();
    }),
    ("rgb_save", |l| {
        l.custom_save(rgb::CHANNEL).unwrap();
    }),
    ("set_keycode_l7_esc_f13", |l| {
        l.set_keycode(7, 0, 0, 0x0068).unwrap();
    }),
    ("macro_count", |l| {
        l.macro_count().unwrap();
    }),
    ("macro_buffer_size", |l| {
        l.macro_buffer_size().unwrap();
    }),
    ("macro_chunk0", |l| {
        l.macro_buffer(28).unwrap();
    }),
    ("macro_guard_ff", |l| {
        l.set_macro_buffer(511, &[0xFF]).unwrap();
    }),
];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/nuphy-air60-v2")
}

/// `op` を新しい偽キーボードに送り、最後の (要求, 応答)。
fn frames(op: Op) -> (Report, Report) {
    let (fake, kb) = FakeVia::air60();
    let mut link = Link::new(fake);
    op(&mut link);
    let b = kb.lock().unwrap();
    (*b.log.last().unwrap(), *b.replies.last().unwrap())
}

#[test]
fn synthetic_frames_match_the_fixtures() {
    let write = std::env::var_os("DEVHUB_WRITE_FIXTURES").is_some();
    for &(name, op) in CASES {
        let (req, resp) = frames(op);
        for (ext, bytes) in [("req", req), ("resp", resp)] {
            let path = dir().join(format!("{name}.{ext}.bin"));
            if write {
                std::fs::write(&path, bytes).unwrap();
            }
            let want = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(want, bytes, "{}", path.display());
        }
    }
}

/// フィクスチャの要所を VIA の仕様 (docs/PROTOCOL_NOTES.md §8.2) と手で突き合わせる
/// (偽キーボード自身の誤りをフィクスチャごと固定しないため)。
#[test]
fn fixtures_follow_the_documented_layout() {
    let read = |name: &str| std::fs::read(dir().join(name)).unwrap();
    // すべて 32 B (report ID なし)。
    for &(name, _) in CASES {
        assert_eq!(read(&format!("{name}.req.bin")).len(), 32, "{name}");
        assert_eq!(read(&format!("{name}.resp.bin")).len(), 32, "{name}");
    }
    // 0x01 → [01, 版 hi, 版 lo] = プロトコル 12。
    assert_eq!(&read("protocol_version.resp.bin")[..3], &[0x01, 0x00, 0x0C]);
    // 未対応のキーボード値は先頭 0xFF、残りは要求のまま。
    let r = read("keycodes_version_unhandled.resp.bin");
    assert_eq!(&r[..2], &[0xFF, 0x06]);
    // 0x11 → [11, 層数]。
    assert_eq!(&read("layer_count.resp.bin")[..2], &[0x11, 8]);
    // 0x12 [offset hi, lo, size] → 4 B 目からキーコード (ビッグエンディアン)。
    let r = read("keymap_chunk0.resp.bin");
    assert_eq!(&r[..4], &[0x12, 0x00, 0x00, 28]);
    assert_eq!(&r[4..6], &[0x00, 0x04]);
    // 0x08 [ch 3, id] → 3 B 目から値。色は [色相, 彩度]。
    assert_eq!(&read("rgb_get_effect.resp.bin")[..4], &[0x08, 3, 2, 1]);
    assert_eq!(&read("rgb_get_color.resp.bin")[..5], &[0x08, 3, 4, 0, 255]);
    assert_eq!(&read("rgb_set_effect_30.req.bin")[..4], &[0x07, 3, 2, 30]);
    assert_eq!(&read("rgb_save.req.bin")[..2], &[0x09, 3]);
    // 0x05 [層, 行, 列, hi, lo]。
    assert_eq!(
        &read("set_keycode_l7_esc_f13.req.bin")[..6],
        &[0x05, 7, 0, 0, 0x00, 0x68]
    );
    assert_eq!(
        &read("macro_buffer_size.resp.bin")[..3],
        &[0x0D, 0x02, 0x00]
    );
    assert_eq!(
        &read("macro_chunk0.resp.bin")[..7],
        &[0x0E, 0, 0, 28, b'h', b'i', 0]
    );
    assert_eq!(
        &read("macro_guard_ff.req.bin")[..5],
        &[0x0F, 0x01, 0xFF, 1, 0xFF]
    );
}
