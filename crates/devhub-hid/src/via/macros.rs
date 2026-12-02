//! VIA の動的マクロバッファと `MacroDef` の相互変換。純粋関数だけで、HID は触らない。
//!
//! バッファは全スロット共通の 1 本 (サイズはコマンド 0x0D)。スロット n の中身は
//! n 個目の 0x00 の後から次の 0x00 まで。中身は QMK の send_string 形式:
//!
//! | バイト列 | 意味 |
//! |---|---|
//! | `01 01 kc` / `01 02 kc` / `01 03 kc` | タップ / 押す / 離す (kc = 8 bit の基本キーコード = HID usage) |
//! | `01 04 "120" 7C` | 120 ms 待つ (10 進の数字列を 0x7C で閉じる) |
//! | 印字可能 ASCII・`\b \t \n \e` | その文字を US 配列で打つ |
//!
//! ファームはバッファ最終バイトが 0 でないとき「書き込み途中」とみなして再生しない
//! (QMK `dynamic_keymap_macro_send`)。書き込み手順は `ViaDriver` 側 (最終バイトで囲む)。

use devhub_core::backend::{HubError, HubResult};
use devhub_core::model::{MacroDef, MacroEdge, MacroEvent, MacroInput};

const PREFIX: u8 = 0x01;
const TAP: u8 = 0x01;
const DOWN: u8 = 0x02;
const UP: u8 = 0x03;
const DELAY: u8 = 0x04;
const DELAY_END: u8 = b'|';
/// 1 回の待ちの上限 (ms)。4 桁に収めてバッファを節約する。
pub const MAX_DELAY_MS: u32 = 9999;
const LSHIFT: u16 = 0xE1;

/// バッファ → スロットごとの中身 (区切りの 0x00 は含まない)。足りないスロットは空。
pub fn split(buf: &[u8], slots: u8) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = buf
        .split(|&b| b == 0)
        .take(slots as usize)
        .map(<[u8]>::to_vec)
        .collect();
    out.resize(slots as usize, Vec::new());
    out
}

/// スロットごとの中身 → `size` バイトのバッファ (各スロットを 0x00 で閉じ、残りは 0)。
pub fn join(slots: &[Vec<u8>], size: usize) -> HubResult<Vec<u8>> {
    let mut buf: Vec<u8> = Vec::with_capacity(size);
    for s in slots {
        buf.extend_from_slice(s);
        buf.push(0);
    }
    if buf.len() > size {
        return Err(HubError::Invalid(format!(
            "マクロが本体のバッファに収まりません ({} / {size} バイト)",
            buf.len()
        )));
    }
    buf.resize(size, 0);
    Ok(buf)
}

/// 1 スロットの中身を読んだ結果。
#[derive(Debug, PartialEq)]
pub struct Decoded {
    pub events: Vec<MacroEvent>,
    /// 全バイトをイベントで表せたか (false = 先頭の待ち・未知のバイトを捨てた)。
    pub exact: bool,
}

fn ev(usage: u16, edge: MacroEdge) -> MacroEvent {
    MacroEvent {
        input: MacroInput::Key(usage),
        edge,
        delay_ms: 0,
    }
}

/// US 配列で `c` を打つキー (HID usage, Shift が要るか)。
fn ascii_key(c: u8) -> Option<(u16, bool)> {
    const SHIFTED_DIGITS: &[u8] = b")!@#$%^&*(";
    const SYMBOLS: &[(u8, u8, u16)] = &[
        (b' ', 0, 0x2C),
        (b'-', b'_', 0x2D),
        (b'=', b'+', 0x2E),
        (b'[', b'{', 0x2F),
        (b']', b'}', 0x30),
        (b'\\', b'|', 0x31),
        (b';', b':', 0x33),
        (b'\'', b'"', 0x34),
        (b'`', b'~', 0x35),
        (b',', b'<', 0x36),
        (b'.', b'>', 0x37),
        (b'/', b'?', 0x38),
    ];
    Some(match c {
        b'a'..=b'z' => (0x04 + (c - b'a') as u16, false),
        b'A'..=b'Z' => (0x04 + (c - b'A') as u16, true),
        b'1'..=b'9' => (0x1E + (c - b'1') as u16, false),
        b'0' => (0x27, false),
        b'\n' => (0x28, false),
        0x1B => (0x29, false),
        0x08 => (0x2A, false),
        b'\t' => (0x2B, false),
        _ => {
            if let Some(i) = SHIFTED_DIGITS.iter().position(|&s| s == c) {
                // ')' は 0、'!' は 1 … の Shift。
                (if i == 0 { 0x27 } else { 0x1E + i as u16 - 1 }, true)
            } else {
                let &(plain, _, usage) = SYMBOLS.iter().find(|s| s.0 == c || s.1 == c)?;
                (usage, c != plain)
            }
        }
    })
}

/// 1 スロットの中身 → イベント列。
pub fn decode(bytes: &[u8]) -> Decoded {
    let mut events: Vec<MacroEvent> = Vec::new();
    let mut exact = true;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b != PREFIX {
            match ascii_key(b) {
                Some((usage, shift)) => {
                    if shift {
                        events.push(ev(LSHIFT, MacroEdge::Down));
                    }
                    events.push(ev(usage, MacroEdge::Down));
                    events.push(ev(usage, MacroEdge::Up));
                    if shift {
                        events.push(ev(LSHIFT, MacroEdge::Up));
                    }
                }
                None => exact = false,
            }
            i += 1;
            continue;
        }
        match (bytes.get(i + 1).copied(), bytes.get(i + 2).copied()) {
            (Some(op @ (TAP | DOWN | UP)), Some(kc)) => {
                let usage = kc as u16;
                if op != UP {
                    events.push(ev(usage, MacroEdge::Down));
                }
                if op != DOWN {
                    events.push(ev(usage, MacroEdge::Up));
                }
                i += 3;
            }
            (Some(DELAY), _) => {
                let digits = bytes[i + 2..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                let ms = bytes[i + 2..i + 2 + digits].iter().fold(0u32, |n, d| {
                    n.saturating_mul(10).saturating_add((d - b'0') as u32)
                });
                // 数字の後の 1 バイト (`|`) はファームが読み捨てる。
                i += 2 + digits + 1;
                match events.last_mut() {
                    Some(last) => last.delay_ms = last.delay_ms.saturating_add(ms),
                    // 先頭の待ちは「イベントの後の待ち」で表せない。
                    None => exact = false,
                }
            }
            _ => {
                exact = false;
                i += 2;
            }
        }
    }
    Decoded { events, exact }
}

/// イベント列 → 1 スロットの中身。押して即離す組はタップ (3 バイト) に畳む。
pub fn encode(events: &[MacroEvent]) -> HubResult<Vec<u8>> {
    let key = |e: &MacroEvent| -> HubResult<u8> {
        match e.input {
            MacroInput::Key(u) if (1..=0xFF).contains(&u) => Ok(u as u8),
            MacroInput::Key(u) => Err(HubError::Invalid(format!(
                "マクロに入れられるのは基本キー (0x01–0xFF) だけです: 0x{u:X}"
            ))),
            MacroInput::Mouse(_) => Err(HubError::Unsupported("マクロのマウス操作")),
        }
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < events.len() {
        let e = &events[i];
        let kc = key(e)?;
        let tap = e.edge == MacroEdge::Down
            && e.delay_ms == 0
            && events
                .get(i + 1)
                .is_some_and(|n| n.edge == MacroEdge::Up && n.input == e.input);
        let (op, delay, step) = match (tap, e.edge) {
            (true, _) => (TAP, events[i + 1].delay_ms, 2),
            (false, MacroEdge::Down) => (DOWN, e.delay_ms, 1),
            (false, MacroEdge::Up) => (UP, e.delay_ms, 1),
        };
        out.extend_from_slice(&[PREFIX, op, kc]);
        if delay > MAX_DELAY_MS {
            return Err(HubError::Invalid(format!(
                "待ち時間は {MAX_DELAY_MS} ms までです: {delay} ms"
            )));
        }
        if delay > 0 {
            out.extend_from_slice(&[PREFIX, DELAY]);
            out.extend_from_slice(delay.to_string().as_bytes());
            out.push(DELAY_END);
        }
        i += step;
    }
    Ok(out)
}

/// スロット `slot` の中身 → 表示用の定義。空スロットは None。
pub fn to_def(slot: usize, bytes: &[u8]) -> Option<MacroDef> {
    if bytes.is_empty() {
        return None;
    }
    let d = decode(bytes);
    let name = if d.exact {
        format!("マクロ {}", slot + 1)
    } else {
        format!("マクロ {} (一部未対応)", slot + 1)
    };
    Some(MacroDef {
        name,
        events: d.events,
        mode: 0,
        repeat: 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use devhub_core::model::MouseFn;

    fn key(u: u16, edge: MacroEdge, delay_ms: u32) -> MacroEvent {
        MacroEvent {
            input: MacroInput::Key(u),
            edge,
            delay_ms,
        }
    }
    use MacroEdge::{Down, Up};

    #[test]
    fn tap_down_up_and_delay_round_trip() {
        // Ctrl を押したまま C をタップ → 50 ms 待つ → Ctrl を離す → A を 1200 ms かけて押す。
        let events = vec![
            key(0xE0, Down, 0),
            key(0x06, Down, 0),
            key(0x06, Up, 50),
            key(0xE0, Up, 0),
            key(0x04, Down, 1200),
            key(0x04, Up, 0),
        ];
        let bytes = encode(&events).unwrap();
        assert_eq!(
            bytes,
            [
                1, 2, 0xE0, // Ctrl 押す
                1, 1, 0x06, // C タップ
                1, 4, b'5', b'0', b'|', // 50 ms
                1, 3, 0xE0, // Ctrl 離す
                1, 2, 0x04, // A 押す
                1, 4, b'1', b'2', b'0', b'0', b'|', // 1200 ms
                1, 3, 0x04, // A 離す
            ]
        );
        let d = decode(&bytes);
        assert!(d.exact);
        assert_eq!(d.events, events);
        // バイト列 → イベント → バイト列も一致 (自分の出力は変えない)。
        assert_eq!(encode(&d.events).unwrap(), bytes);
    }

    #[test]
    fn text_is_typed_with_the_us_layout() {
        // VIA のマクロ編集画面で入れた文字列はそのまま ASCII で入っている。
        let d = decode(b"aB1!\n");
        assert!(d.exact);
        let s = |u| [key(u, Down, 0), key(u, Up, 0)];
        let shifted = |u| {
            [
                key(LSHIFT, Down, 0),
                key(u, Down, 0),
                key(u, Up, 0),
                key(LSHIFT, Up, 0),
            ]
        };
        let mut want = Vec::new();
        want.extend(s(0x04));
        want.extend(shifted(0x05));
        want.extend(s(0x1E));
        want.extend(shifted(0x1E));
        want.extend(s(0x28));
        assert_eq!(d.events, want);
        for (c, usage, shift) in [
            (b')', 0x27, true),
            (b'(', 0x26, true),
            (b'0', 0x27, false),
            (b'~', 0x35, true),
            (b'/', 0x38, false),
            (b'?', 0x38, true),
            (b' ', 0x2C, false),
            (b'\t', 0x2B, false),
        ] {
            assert_eq!(ascii_key(c), Some((usage, shift)), "{}", c as char);
        }
        assert_eq!(ascii_key(0x7F), None);
    }

    #[test]
    fn unrepresentable_bytes_are_flagged() {
        // 先頭の待ち・非 ASCII・未知の 0x01 系列。
        for bytes in [
            &[1, 4, b'9', b'|', 1, 1, 4][..],
            &[0xE3, 0x81, 0x82],
            &[1, 9, 4],
        ] {
            assert!(!decode(bytes).exact, "{bytes:?}");
        }
        let def = to_def(2, &[0xE3]).unwrap();
        assert_eq!(def.name, "マクロ 3 (一部未対応)");
        assert_eq!(to_def(0, &[]), None);
    }

    #[test]
    fn encode_rejects_what_the_buffer_cannot_hold() {
        let mouse = MacroEvent {
            input: MacroInput::Mouse(MouseFn::Left),
            edge: Down,
            delay_ms: 0,
        };
        assert!(matches!(encode(&[mouse]), Err(HubError::Unsupported(_))));
        // 0x00 はスロットの区切りなので書けない。0x100 以上は 8 bit に収まらない。
        assert!(encode(&[key(0, Down, 0)]).is_err());
        assert!(encode(&[key(0x100, Down, 0)]).is_err());
        assert!(encode(&[key(0x04, Down, MAX_DELAY_MS + 1)]).is_err());
        assert!(encode(&[key(0x04, Down, MAX_DELAY_MS)]).is_ok());
    }

    #[test]
    fn split_and_join_keep_the_other_slots() {
        let buf = [1, 1, 4, 0, 0, b'h', b'i', 0, 0, 0];
        let slots = split(&buf, 4);
        assert_eq!(slots, [vec![1, 1, 4], vec![], b"hi".to_vec(), vec![]]);
        assert_eq!(join(&slots, buf.len()).unwrap(), buf);
        // スロット数より区切りが少なくても、多くても数はそろえる。
        assert_eq!(split(&[], 3), vec![Vec::<u8>::new(); 3]);
        assert_eq!(
            split(&[b'a', 0, b'b', 0, b'c', 0], 2),
            [b"a".to_vec(), b"b".to_vec()]
        );
        // 収まらなければ書かない。ちょうどなら最終バイトは区切りの 0。
        assert!(join(&[vec![b'a'; 4]], 4).is_err());
        assert_eq!(join(&[vec![b'a'; 3]], 4).unwrap(), [b'a', b'a', b'a', 0]);
    }
}
