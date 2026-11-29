//! HID++ 2.0 オンボードプロファイル (feature 0x8100) のバイト列 ⇔ 契約の型。I/O は一切しない。
//!
//! レイアウトは libratbag (`src/hidpp20.c` の `union hidpp20_internal_profile`、MIT) を
//! プロトコルの参考にし、G Pro Wireless (046d:c539 経由) の実機ダンプで確かめた。
//!
//! 書き込みはセクタ丸ごとの read-modify-write。`Profile` は生バイトを持ち、型付きの
//! アクセサは自分の知っている位置だけを書き換える (知らないバイトはそのまま残る)。
//! 最後に `seal()` で末尾 CRC を付け直す。

use devhub_core::backend::{HubError, HubResult};
use devhub_core::model::*;

/// プロファイル/ディレクトリセクタの末尾 2 バイト = CRC-16/CCITT-FALSE
/// (poly 0x1021, init 0xFFFF, 反転なし) を big-endian で格納。
pub fn crc_ccitt(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// セクタ末尾の CRC が正しいか。
pub fn sector_crc_ok(sector: &[u8]) -> bool {
    let n = sector.len();
    n >= 2 && crc_ccitt(&sector[..n - 2]) == u16::from_be_bytes([sector[n - 2], sector[n - 1]])
}

// ==================================================================== 記述子

/// getProfilesDescription (fn0) の応答。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Desc {
    pub memory_model: u8,
    pub profile_format: u8,
    pub macro_format: u8,
    pub profile_count: u8,
    pub rom_profile_count: u8,
    pub button_count: u8,
    pub sector_count: u8,
    pub sector_size: u16,
    pub mechanical_layout: u8,
    pub various_info: u8,
}

impl Desc {
    /// `01 03 01 05 01 08 10 00 ff 0a 04` → model 1, format 3, macro 1, 5 枚, ROM 1 枚,
    /// ボタン 8, セクタ 16 個 × 0x00FF バイト。
    pub fn parse(p: &[u8]) -> Option<Desc> {
        if p.len() < 11 {
            return None;
        }
        Some(Desc {
            memory_model: p[0],
            profile_format: p[1],
            macro_format: p[2],
            profile_count: p[3],
            rom_profile_count: p[4],
            button_count: p[5],
            sector_count: p[6],
            sector_size: u16::from_be_bytes([p[7], p[8]]),
            mechanical_layout: p[9],
            various_info: p[10],
        })
    }

    /// このモジュールのレイアウトで読み書きしてよい形式か (libratbag の validate と同じ範囲)。
    /// セクタはプロファイル本体 (0xFC バイト) + CRC が収まる大きさが要る。
    pub fn supported(&self) -> bool {
        self.memory_model == 1
            && (1..=5).contains(&self.profile_format)
            && self.macro_format == 1
            && self.sector_size >= 0xFF
    }
}

// ==================================================================== ディレクトリ

/// ユーザーディレクトリ (セクタ 0x0000) の 1 行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirEntry {
    /// ディレクトリ内の位置 (1 始まり)。setCurrentProfile / getCurrentProfile はこの番号。
    pub position: u8,
    pub sector: u16,
    pub enabled: bool,
}

/// プロファイルディレクトリ。行は `[sector BE, enabled, ?]` の 4 バイト、0xFFFF で終端。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Directory {
    pub entries: Vec<DirEntry>,
}

impl Directory {
    /// セクタ全体を解釈する。CRC が合わなければ None (未初期化/壊れている)。
    pub fn parse(sector: &[u8], max: usize) -> Option<Directory> {
        if !sector_crc_ok(sector) {
            return None;
        }
        let body = &sector[..sector.len() - 2];
        let mut entries = Vec::new();
        for (i, e) in body.chunks_exact(4).take(max).enumerate() {
            let s = u16::from_be_bytes([e[0], e[1]]);
            if s == 0xFFFF {
                break;
            }
            entries.push(DirEntry {
                position: (i + 1) as u8,
                sector: s,
                enabled: e[2] != 0,
            });
        }
        Some(Directory { entries })
    }

    pub fn enabled(&self) -> Vec<DirEntry> {
        self.entries.iter().copied().filter(|e| e.enabled).collect()
    }
}

// ==================================================================== プロファイル

mod off {
    pub const REPORT_RATE: usize = 0x00;
    pub const DEFAULT_DPI: usize = 0x01;
    pub const DPI: usize = 0x03;
    pub const BUTTONS: usize = 0x20;
    pub const LEDS: usize = 0xD0;
    pub const ALT_LEDS: usize = 0xE6;
}

/// DPI スロット数 (プロファイル形式で固定)。
pub const DPI_SLOTS: usize = 5;
/// ボタン割当の最大数 (プロファイル形式で固定)。
pub const MAX_BUTTONS: usize = 16;
/// LED 設定の数 (プロファイル形式で固定)。
pub const MAX_LEDS: usize = 2;
const LED_LEN: usize = 11;

/// プロファイルセクタ 1 枚 (生バイト)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub bytes: Vec<u8>,
}

impl Profile {
    /// セクタ全体 (CRC 込み)。プロファイル本体が収まらない長さなら None。
    pub fn new(bytes: Vec<u8>) -> Option<Profile> {
        (bytes.len() >= 0xFF).then_some(Profile { bytes })
    }

    pub fn crc_ok(&self) -> bool {
        sector_crc_ok(&self.bytes)
    }

    /// 末尾 CRC を付け直す。書き込み直前に必ず呼ぶ。
    pub fn seal(&mut self) {
        let n = self.bytes.len();
        let crc = crc_ccitt(&self.bytes[..n - 2]);
        self.bytes[n - 2..].copy_from_slice(&crc.to_be_bytes());
    }

    /// レポート間隔 (ms)。1 = 1000Hz。
    pub fn report_rate_ms(&self) -> u8 {
        self.bytes[off::REPORT_RATE]
    }
    pub fn set_report_rate_ms(&mut self, ms: u8) {
        self.bytes[off::REPORT_RATE] = ms;
    }

    /// 電源投入/プロファイル読み込み時の DPI スロット番号。
    pub fn default_stage(&self) -> u8 {
        self.bytes[off::DEFAULT_DPI]
    }
    pub fn set_default_stage(&mut self, slot: u8) {
        self.bytes[off::DEFAULT_DPI] = slot;
    }

    /// DPI スロット (little-endian)。0 / 0xFFFF は未使用。
    pub fn dpi_slots(&self) -> [u16; DPI_SLOTS] {
        std::array::from_fn(|i| {
            let o = off::DPI + i * 2;
            u16::from_le_bytes([self.bytes[o], self.bytes[o + 1]])
        })
    }

    /// 使用中のスロット `(slot 番号, dpi)`。
    pub fn stages(&self) -> Vec<(usize, u32)> {
        self.dpi_slots()
            .into_iter()
            .enumerate()
            .filter(|&(_, d)| d != 0 && d != 0xFFFF)
            .map(|(i, d)| (i, d as u32))
            .collect()
    }

    /// 先頭から詰めて書き、残りのスロットは 0 (未使用) にする。
    pub fn set_stages(&mut self, dpis: &[u32]) -> HubResult<()> {
        if dpis.is_empty() || dpis.len() > DPI_SLOTS {
            return Err(HubError::Invalid(format!(
                "DPI ステージ数は 1–{DPI_SLOTS} 個です"
            )));
        }
        for i in 0..DPI_SLOTS {
            let v = match dpis.get(i) {
                Some(&d) => u16::try_from(d)
                    .ok()
                    .filter(|&d| d != 0 && d != 0xFFFF)
                    .ok_or_else(|| HubError::Invalid(format!("DPI {d}")))?,
                None => 0,
            };
            let o = off::DPI + i * 2;
            self.bytes[o..o + 2].copy_from_slice(&v.to_le_bytes());
        }
        Ok(())
    }

    pub fn button(&self, i: usize) -> [u8; 4] {
        let o = off::BUTTONS + i * 4;
        [
            self.bytes[o],
            self.bytes[o + 1],
            self.bytes[o + 2],
            self.bytes[o + 3],
        ]
    }
    pub fn set_button(&mut self, i: usize, b: [u8; 4]) {
        let o = off::BUTTONS + i * 4;
        self.bytes[o..o + 4].copy_from_slice(&b);
    }

    pub fn led(&self, i: usize) -> [u8; LED_LEN] {
        let o = off::LEDS + i * LED_LEN;
        std::array::from_fn(|k| self.bytes[o + k])
    }
    /// LED 設定を書く。代替 LED (alt_leds) は使われている (全 0xFF でない) ときだけ同じ値にそろえる
    /// (libratbag は常に書くが、G HUB は未使用のまま 0xFF で残すので、それに合わせて触らない)。
    pub fn set_led(&mut self, i: usize, led: [u8; LED_LEN]) {
        let o = off::LEDS + i * LED_LEN;
        self.bytes[o..o + LED_LEN].copy_from_slice(&led);
        let a = off::ALT_LEDS + i * LED_LEN;
        if self.bytes[a..a + LED_LEN].iter().any(|&b| b != 0xFF) {
            self.bytes[a..a + LED_LEN].copy_from_slice(&led);
        }
    }
}

// ==================================================================== ボタン割当

/// マウスボタンのビット (`80 01 hi lo` の BE マスク)。
const MOUSE_BITS: &[(u16, MouseFn)] = &[
    (0x0001, MouseFn::Left),
    (0x0002, MouseFn::Right),
    (0x0004, MouseFn::Middle),
    (0x0008, MouseFn::Back),
    (0x0010, MouseFn::Forward),
];

/// 特殊機能 (`90 code profile 00`)。この表に無いコード (DPI 既定値・DPI シフト・
/// プロファイル上下…) は `Unsupported` のまま往復させる。
const SPECIALS: &[(u8, ButtonAction)] = &[
    (0x01, ButtonAction::Mouse(MouseFn::ScrollLeft)),
    (0x02, ButtonAction::Mouse(MouseFn::ScrollRight)),
    (0x03, ButtonAction::Dpi(DpiFn::Up)),
    (0x04, ButtonAction::Dpi(DpiFn::Down)),
    (0x05, ButtonAction::Dpi(DpiFn::Cycle)),
    (0x0A, ButtonAction::ProfileCycle),
    (0x0B, ButtonAction::GShift),
];

/// HID Consumer page (0x0C) の usage ⇔ `MediaFn`。
const CONSUMER: &[(u16, MediaFn)] = &[
    (0x00CD, MediaFn::PlayPause),
    (0x00B7, MediaFn::Stop),
    (0x00B5, MediaFn::Next),
    (0x00B6, MediaFn::Prev),
    (0x00E9, MediaFn::VolumeUp),
    (0x00EA, MediaFn::VolumeDown),
    (0x00E2, MediaFn::Mute),
    (0x0192, MediaFn::Calculator),
    (0x0194, MediaFn::MyComputer),
    (0x0196, MediaFn::Browser),
    (0x018A, MediaFn::Mail),
    (0x006F, MediaFn::BrightnessUp),
    (0x0070, MediaFn::BrightnessDown),
    (0x0227, MediaFn::Refresh),
];

fn decode_typed(b: [u8; 4]) -> Option<ButtonAction> {
    let w = u16::from_be_bytes([b[2], b[3]]);
    match (b[0], b[1]) {
        (0xFF, _) => Some(ButtonAction::Disabled),
        (0x80, 0x01) => MOUSE_BITS
            .iter()
            .find(|(m, _)| *m == w)
            .map(|(_, f)| ButtonAction::Mouse(*f)),
        (0x80, 0x02) => Some(ButtonAction::Key(KeyStroke {
            mods: b[2],
            usage: b[3] as u16,
        })),
        (0x80, 0x03) => CONSUMER
            .iter()
            .find(|(u, _)| *u == w)
            .map(|(_, m)| ButtonAction::Media(*m)),
        (0x90, code) => SPECIALS
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, a)| a.clone()),
        _ => None,
    }
}

/// 4 バイトの割当 → `ButtonAction`。型に直して書き戻すと元のバイト列にならないもの
/// (マクロ・DPI シフト・未知の種別・余計なバイト付き) は `Unsupported` で生バイトを持つ。
pub fn decode_binding(b: [u8; 4]) -> ButtonAction {
    match decode_typed(b) {
        Some(a) if encode_binding(&a).ok() == Some(b) => a,
        _ => ButtonAction::Unsupported {
            ty: b[0],
            params: b[1..].to_vec(),
        },
    }
}

/// `ButtonAction` → 4 バイトの割当。表せない動作は `Unsupported` エラー。
pub fn encode_binding(a: &ButtonAction) -> HubResult<[u8; 4]> {
    match a {
        ButtonAction::Disabled => Ok([0xFF; 4]),
        ButtonAction::Mouse(f) => {
            if let Some((m, _)) = MOUSE_BITS.iter().find(|(_, x)| x == f) {
                let [hi, lo] = m.to_be_bytes();
                return Ok([0x80, 0x01, hi, lo]);
            }
            special_code(a)
                .map(|c| [0x90, c, 0, 0])
                .ok_or(HubError::Unsupported("このマウス動作 (Logicool)"))
        }
        ButtonAction::Key(k) => {
            let usage = u8::try_from(k.usage)
                .map_err(|_| HubError::Invalid(format!("キー {}", k.usage)))?;
            Ok([0x80, 0x02, k.mods, usage])
        }
        ButtonAction::Media(m) => {
            let (u, _) = CONSUMER
                .iter()
                .find(|(_, x)| x == m)
                .ok_or(HubError::Unsupported("このメディアキー (Logicool)"))?;
            let [hi, lo] = u.to_be_bytes();
            Ok([0x80, 0x03, hi, lo])
        }
        ButtonAction::Dpi(_) | ButtonAction::ProfileCycle | ButtonAction::GShift => special_code(a)
            .map(|c| [0x90, c, 0, 0])
            .ok_or(HubError::Unsupported("DPI シフト (Logicool)")),
        ButtonAction::Unsupported { ty, params } => match params.as_slice() {
            [a, b, c] => Ok([*ty, *a, *b, *c]),
            _ => Err(HubError::Invalid("割当の生データは 3 バイトです".into())),
        },
        ButtonAction::Fire { .. } => Err(HubError::Unsupported("連射 (Logicool)")),
        ButtonAction::Macro { .. } => Err(HubError::Unsupported("マクロ (Logicool)")),
        ButtonAction::PollingCycle => Err(HubError::Unsupported("ポーリング切替 (Logicool)")),
        ButtonAction::ScrollModeToggle => Err(HubError::Unsupported("スクロール切替 (Logicool)")),
    }
}

fn special_code(a: &ButtonAction) -> Option<u8> {
    SPECIALS.iter().find(|(_, x)| x == a).map(|(c, _)| *c)
}

// ==================================================================== LED

/// LED の動作モード (11 バイトの先頭)。
pub mod led_mode {
    pub const OFF: u8 = 0x00;
    pub const FIXED: u8 = 0x01;
    pub const CYCLE: u8 = 0x03;
    pub const BREATHING: u8 = 0x0A;
}

/// UI の速度目盛り (1..=SPEED_MAX、大きいほど速い) ⇔ 周期 ms = (21 - speed) × 1000。
pub const SPEED_MAX: u8 = 20;

fn speed_of_period(ms: u16) -> u8 {
    let s = 21 - (ms as i32 + 500) / 1000;
    s.clamp(1, SPEED_MAX as i32) as u8
}

fn period_of_speed(speed: u8) -> u16 {
    (21 - speed.clamp(1, SPEED_MAX) as u16) * 1000
}

/// 輝度: 1..=100 %、保存値 0 は 100 を意味する。
fn intensity_in(b: u8) -> u8 {
    if b == 0 || b > 100 {
        100
    } else {
        b
    }
}

fn intensity_out(pct: u8) -> u8 {
    match pct {
        100.. => 0,
        0 => 1,
        p => p,
    }
}

/// サイクル/呼吸の周期 ms (固定・消灯には無い)。
pub fn led_period_ms(led: &[u8; LED_LEN]) -> Option<u16> {
    match led[0] {
        led_mode::CYCLE => Some(u16::from_be_bytes([led[6], led[7]])),
        led_mode::BREATHING => Some(u16::from_be_bytes([led[4], led[5]])),
        _ => None,
    }
}

/// 11 バイトの LED 設定 → `LightingState`。未知のモードは effect に生のモード番号を入れる。
pub fn decode_led(led: &[u8; LED_LEN]) -> LightingState {
    let rgb = Rgb::new(led[1], led[2], led[3]);
    let speed = led_period_ms(led).map_or(10, speed_of_period);
    let (on, effect, color, brightness) = match led[0] {
        led_mode::OFF => (false, led_mode::FIXED, rgb, 100),
        led_mode::CYCLE => (true, led_mode::CYCLE, Rgb::default(), intensity_in(led[8])),
        led_mode::BREATHING => (true, led_mode::BREATHING, rgb, intensity_in(led[7])),
        m => (true, m, rgb, 100),
    };
    LightingState {
        on,
        effect,
        color,
        brightness,
        speed,
        direction: 0,
        per_key: Default::default(),
        zone_on: vec![],
        palette: vec![],
        palette_sel: 0,
        color_correction: None,
    }
}

/// `LightingState` → 11 バイト。同じモードのままなら `cur` の知らないバイト
/// (呼吸の波形など) を残す。
pub fn encode_led(cur: &[u8; LED_LEN], s: &LightingState) -> HubResult<[u8; LED_LEN]> {
    let mode = if s.on { s.effect } else { led_mode::OFF };
    let mut b = if cur[0] == mode { *cur } else { [0u8; LED_LEN] };
    b[0] = mode;
    match mode {
        led_mode::OFF => {}
        led_mode::FIXED => {
            b[1..4].copy_from_slice(&[s.color.r, s.color.g, s.color.b]);
        }
        led_mode::CYCLE => {
            b[6..8].copy_from_slice(&period_of_speed(s.speed).to_be_bytes());
            b[8] = intensity_out(s.brightness);
        }
        led_mode::BREATHING => {
            b[1..4].copy_from_slice(&[s.color.r, s.color.g, s.color.b]);
            b[4..6].copy_from_slice(&period_of_speed(s.speed).to_be_bytes());
            b[7] = intensity_out(s.brightness);
        }
        _ => return Err(HubError::Unsupported("この発光パターン (Logicool)")),
    }
    Ok(b)
}

// ==================================================================== テスト

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// G Pro Wireless 実機のプロファイルセクタ 0x0001 (255 B、2026-11 ダンプ)。
    pub(crate) fn fixture() -> Vec<u8> {
        let mut s = vec![0xFFu8; 255];
        let rows: &[(usize, &[u8])] = &[
            (
                0x000,
                &[
                    0x01, 0x01, 0x00, 0x90, 0x01, 0x20, 0x03, 0x40, 0x06, 0x80, 0x0c, 0x00, 0x19,
                    0xff, 0xff, 0xff,
                ],
            ),
            (0x010, &[0xff, 0x00]),
            (
                0x020,
                &[
                    0x80, 0x01, 0x00, 0x01, 0x80, 0x01, 0x00, 0x02, 0x80, 0x01, 0x00, 0x04, 0x80,
                    0x01, 0x00, 0x08,
                ],
            ),
            (
                0x030,
                &[
                    0x80, 0x01, 0x00, 0x10, 0x90, 0x05, 0x00, 0x00, 0x80, 0x01, 0x00, 0x08, 0x80,
                    0x01, 0x00, 0x10,
                ],
            ),
            (
                0x0d0,
                &[
                    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1f, 0x40, 0x00, 0x00, 0x00, 0x03, 0x00,
                    0x00, 0x00, 0x00,
                ],
            ),
            (0x0e0, &[0x00, 0x1f, 0x40, 0x00, 0x00, 0x00]),
            (0x0fd, &[0xce, 0x92]),
        ];
        for (o, b) in rows {
            s[*o..*o + b.len()].copy_from_slice(b);
        }
        s
    }

    /// 実機のユーザーディレクトリ (セクタ 0x0000)。
    fn dir_fixture() -> Vec<u8> {
        let mut s = vec![0xFFu8; 255];
        let head = [
            0x00, 0x01, 0x01, 0xff, 0x00, 0x02, 0x00, 0xff, 0x00, 0x03, 0x00, 0xff, 0x00, 0x04,
            0x00, 0xff, 0x00, 0x05, 0x00, 0xff,
        ];
        s[..head.len()].copy_from_slice(&head);
        s[253] = 0x40;
        s[254] = 0x37;
        s
    }

    #[test]
    fn crc_matches_device() {
        let f = fixture();
        assert_eq!(crc_ccitt(&f[..253]), 0xCE92);
        assert!(Profile::new(f).unwrap().crc_ok());
        assert!(sector_crc_ok(&dir_fixture()));
        // CRC-16/CCITT-FALSE の検査値。
        assert_eq!(crc_ccitt(b"123456789"), 0x29B1);
    }

    #[test]
    fn desc_parses_measured_reply() {
        let d = Desc::parse(&[
            0x01, 0x03, 0x01, 0x05, 0x01, 0x08, 0x10, 0x00, 0xff, 0x0a, 0x04,
        ])
        .unwrap();
        assert_eq!(d.profile_count, 5);
        assert_eq!(d.button_count, 8);
        assert_eq!(d.sector_size, 255);
        assert!(d.supported());
    }

    #[test]
    fn directory_has_one_enabled_profile() {
        let d = Directory::parse(&dir_fixture(), 5).unwrap();
        assert_eq!(d.entries.len(), 5);
        assert_eq!(
            d.enabled(),
            vec![DirEntry {
                position: 1,
                sector: 1,
                enabled: true
            }]
        );
        // CRC が壊れていれば未初期化扱い。
        let mut bad = dir_fixture();
        bad[254] ^= 1;
        assert!(Directory::parse(&bad, 5).is_none());
    }

    #[test]
    fn profile_fields_decode() {
        let p = Profile::new(fixture()).unwrap();
        assert_eq!(p.report_rate_ms(), 1);
        assert_eq!(p.default_stage(), 1);
        let dpis: Vec<u32> = p.stages().into_iter().map(|(_, d)| d).collect();
        assert_eq!(dpis, vec![400, 800, 1600, 3200, 6400]);
    }

    #[test]
    fn buttons_decode_to_expected_actions() {
        let p = Profile::new(fixture()).unwrap();
        let got: Vec<ButtonAction> = (0..8).map(|i| decode_binding(p.button(i))).collect();
        use ButtonAction::*;
        assert_eq!(
            got,
            vec![
                Mouse(MouseFn::Left),
                Mouse(MouseFn::Right),
                Mouse(MouseFn::Middle),
                Mouse(MouseFn::Back),
                Mouse(MouseFn::Forward),
                Dpi(DpiFn::Cycle),
                Mouse(MouseFn::Back),
                Mouse(MouseFn::Forward),
            ]
        );
    }

    #[test]
    fn bindings_roundtrip_byte_for_byte() {
        let p = Profile::new(fixture()).unwrap();
        let mut samples: Vec<[u8; 4]> = (0..MAX_BUTTONS).map(|i| p.button(i)).collect();
        samples.extend([
            [0x80, 0x02, 0x00, 0x04], // a
            [0x80, 0x02, 0x05, 0x06], // Ctrl+Alt+c
            [0x80, 0x03, 0x00, 0xCD], // 再生/一時停止
            [0x80, 0x03, 0x02, 0x27], // 更新
            [0x80, 0x03, 0x01, 0x23], // 表に無い consumer usage
            [0xFF, 0xFF, 0xFF, 0xFF], // 無効
            [0x90, 0x0A, 0x00, 0x00], // プロファイル循環
            [0x90, 0x07, 0x00, 0x00], // DPI シフト
            [0x90, 0x0B, 0x00, 0x00], // G-shift
            [0x90, 0x05, 0x01, 0x00], // 余計なバイト付き DPI 循環
            [0x80, 0x01, 0x00, 0x20], // 6 番目のマウスボタン
            [0x80, 0x01, 0x00, 0x03], // 複数ボタン同時
            [0x00, 0x03, 0x00, 0x10], // マクロ
            [0x42, 0x01, 0x02, 0x03], // 未知の種別
        ]);
        for b in samples {
            let a = decode_binding(b);
            assert_eq!(encode_binding(&a).unwrap(), b, "{b:02x?} → {a:?}");
        }
        assert_eq!(
            decode_binding([0x90, 0x0B, 0x00, 0x00]),
            ButtonAction::GShift
        );
        assert_eq!(
            decode_binding([0x90, 0x07, 0x00, 0x00]),
            ButtonAction::Unsupported {
                ty: 0x90,
                params: vec![0x07, 0, 0]
            }
        );
        assert_eq!(
            decode_binding([0x80, 0x03, 0x00, 0xCD]),
            ButtonAction::Media(MediaFn::PlayPause)
        );
        assert!(encode_binding(&ButtonAction::Dpi(DpiFn::Shift(800))).is_err());
        assert!(encode_binding(&ButtonAction::Mouse(MouseFn::DoubleClick)).is_err());
    }

    #[test]
    fn led_decodes_cycle_8000ms() {
        let p = Profile::new(fixture()).unwrap();
        for i in 0..MAX_LEDS {
            let led = p.led(i);
            assert_eq!(led[0], led_mode::CYCLE);
            assert_eq!(led_period_ms(&led), Some(8000));
            let s = decode_led(&led);
            assert!(s.on);
            assert_eq!(s.effect, led_mode::CYCLE);
            assert_eq!(s.brightness, 100);
            assert_eq!(period_of_speed(s.speed), 8000);
            // 同じ状態を書き戻すとバイト列は変わらない。
            assert_eq!(encode_led(&led, &s).unwrap(), led);
        }
    }

    #[test]
    fn led_encodes_fixed_breathing_off() {
        let cur = Profile::new(fixture()).unwrap().led(0);
        let mut s = decode_led(&cur);
        s.effect = led_mode::FIXED;
        s.color = Rgb::hex(0x12_34_56);
        let b = encode_led(&cur, &s).unwrap();
        assert_eq!(b, [0x01, 0x12, 0x34, 0x56, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(decode_led(&b).color, Rgb::hex(0x12_34_56));

        s.effect = led_mode::BREATHING;
        s.speed = 18; // 3000 ms
        s.brightness = 40;
        let b = encode_led(&cur, &s).unwrap();
        assert_eq!(b, [0x0A, 0x12, 0x34, 0x56, 0x0B, 0xB8, 0, 40, 0, 0, 0]);
        let back = decode_led(&b);
        assert_eq!((back.speed, back.brightness), (18, 40));

        s.on = false;
        let b = encode_led(&cur, &s).unwrap();
        assert_eq!(b[0], led_mode::OFF);
        assert!(!decode_led(&b).on);

        s.on = true;
        s.effect = 0x05;
        assert!(encode_led(&cur, &s).is_err());
    }

    #[test]
    fn changing_stages_touches_only_dpi_bytes() {
        let orig = fixture();
        let mut p = Profile::new(orig.clone()).unwrap();
        p.set_stages(&[800, 1600, 25600]).unwrap();
        p.seal();
        assert!(p.crc_ok());
        let dpi_and_crc = |i: usize| (0x03..0x0D).contains(&i) || i >= 253;
        for (i, (a, b)) in orig.iter().zip(&p.bytes).enumerate() {
            if !dpi_and_crc(i) {
                assert_eq!(a, b, "byte {i:#04x} が変わった");
            }
        }
        let dpis: Vec<u32> = p.stages().into_iter().map(|(_, d)| d).collect();
        assert_eq!(dpis, vec![800, 1600, 25600]);
        assert_eq!(&p.bytes[0x09..0x0D], &[0, 0, 0, 0]);
        assert!(p.set_stages(&[]).is_err());
        assert!(p.set_stages(&[400; 6]).is_err());
        assert!(p.set_stages(&[70_000]).is_err());
    }

    #[test]
    fn set_button_and_led_keep_other_bytes() {
        let orig = fixture();
        let mut p = Profile::new(orig.clone()).unwrap();
        p.set_button(3, [0x80, 0x02, 0x00, 0x04]);
        p.set_led(1, [0x01, 1, 2, 3, 0, 0, 0, 0, 0, 0, 0]);
        p.seal();
        assert!(p.crc_ok());
        let changed = |i: usize| (0x2C..0x30).contains(&i) || (0xDB..0xE6).contains(&i) || i >= 253;
        for (i, (a, b)) in orig.iter().zip(&p.bytes).enumerate() {
            if !changed(i) {
                assert_eq!(a, b, "byte {i:#04x} が変わった");
            }
        }
        assert_eq!(p.led(1)[..4], [0x01, 1, 2, 3]);
        // 使われている代替 LED は同じ値にそろう。
        p.bytes[0xF1..0xFC].fill(0);
        p.set_led(1, [0x01, 4, 5, 6, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(p.bytes[0xF1..0xF5], [0x01, 4, 5, 6]);
    }
}
