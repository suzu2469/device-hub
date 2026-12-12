//! Logicool G600 (046d:c24a、有線) — HID++ ではなく独自の feature report で話す MMO マウス。
//!
//! プロトコルの参考は libratbag (`src/driver-logitech-g600.c`、MIT)。レイアウトは実機の
//! 読み取りで確かめた (docs/PROTOCOL_NOTES.md §7)。
//!
//! - 設定用コレクションは if=1 の FF80:80。使うのは feature report だけ:
//!   0xF0 (4 B) = 現在のプロファイル/DPI スロットの読み取りと切り替え、
//!   0xF3–0xF5 (154 B) = プロファイル 0–2。
//! - 書き込みはプロファイル 1 枚丸ごとの read-modify-write。`Report` は生バイトを持ち、
//!   型付きのアクセサは自分の知っている位置だけを書き換える (知らないバイトはそのまま残る)。
//! - ボタンは 20 個 × 2 レイヤー (通常 / G-shift)。UI には 40 スロットとして並べる
//!   (0..20 = 通常、20..40 = G-shift 側)。
//! - 機能の問い合わせは無いので caps は固定。
//! - 本体は 0xF0 の変化 (ほかのプログラムがホストモードへ入れた・本体のボタンでプロファイルを
//!   切り替えた等) を知らせないので、`poll_changed` で 0xF0 を前回の `read` と読み比べる。

use devhub_core::backend::*;
use devhub_core::model::*;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// プロファイル report の長さ (report id を含む)。
pub const REPORT_LEN: usize = 154;
/// 0xF0 report の長さ (report id を含む)。
const ACTIVE_LEN: usize = 4;
const ID_ACTIVE: u8 = 0xF0;
const ID_PROFILE0: u8 = 0xF3;
/// オンボードプロファイル数 (0xF3–0xF5)。
pub const PROFILES: u8 = 3;
/// 1 レイヤーのボタン数 (G1–G20)。
pub const BUTTONS: usize = 20;
/// UI に並べるボタンスロット数 (通常 20 + G-shift 20)。
pub const SLOTS: usize = BUTTONS * 2;
/// DPI スロット数。
pub const DPI_SLOTS: usize = 4;
const DPI_MIN: u32 = 200;
const DPI_MAX: u32 = 8200;
/// DPI の保存値 1 あたりの DPI (= 刻み)。
const DPI_UNIT: u32 = 50;

/// プロファイル report のオフセット (libratbag `struct logitech_g600_profile_report`)。
mod off {
    pub const LED_RGB: usize = 1;
    pub const LED_EFFECT: usize = 4;
    pub const LED_DURATION: usize = 5;
    pub const RATE: usize = 11;
    pub const DPI_SHIFT: usize = 12;
    pub const DEFAULT_SLOT: usize = 13;
    pub const DPI: usize = 14;
    pub const BUTTONS: usize = 31;
    pub const GSHIFT_RGB: usize = 91;
    pub const GSHIFT_BUTTONS: usize = 94;
}

// ==================================================================== 0xF0 (現在の状態)

/// 0xF0 の読み取り: bit 0 = ホストモード、bit 1..2 = DPI スロット (0 始まり)、
/// bit 4..7 = プロファイル (0 始まり)。bit 3 の意味は分かっていない (実機では 1)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Active {
    pub profile: u8,
    pub slot: u8,
    /// ホストモード (G HUB が制御)。この間 G9–G20 などのキー割り当ては本体から出ず、
    /// G HUB が受けて処理する。G HUB を閉じたままだと反応しない。
    pub host: bool,
}

impl Active {
    pub fn parse(b: &[u8]) -> HubResult<Active> {
        let &[ID_ACTIVE, v, ..] = b else {
            return Err(HubError::Protocol(format!(
                "0xF0 の応答が不正です: {b:02x?}"
            )));
        };
        let a = Active {
            profile: v >> 4,
            slot: (v >> 1) & 0b11,
            host: v & 0x01 != 0,
        };
        if a.profile >= PROFILES {
            return Err(HubError::Protocol(format!(
                "現在のプロファイル番号 {} が範囲外です",
                a.profile
            )));
        }
        Ok(a)
    }
}

/// 0xF0 の書き込み: DPI スロットを切り替える。ホストモードからも抜ける (実機確認)。
fn slot_command(slot: u8) -> [u8; ACTIVE_LEN] {
    [ID_ACTIVE, 0x40 | (slot << 1), 0, 0]
}

/// 0xF0 の書き込み: ホストモードに入る。スロットは変わらない (`0x43` も同じ — 実機確認)。
const HOST_COMMAND: [u8; ACTIVE_LEN] = [ID_ACTIVE, 0x41, 0, 0];

/// DPI スロットを切り替え、モードは元のまま (`host`) にする。
fn slot_commands(slot: u8, host: bool) -> Vec<[u8; ACTIVE_LEN]> {
    let mut v = vec![slot_command(slot)];
    if host {
        v.push(HOST_COMMAND);
    }
    v
}

/// 0xF0 の書き込み: プロファイルを切り替える。
fn profile_command(profile: u8) -> [u8; ACTIVE_LEN] {
    [ID_ACTIVE, 0x80 | (profile << 4), 0, 0]
}

// ==================================================================== プロファイル (0xF3–0xF5)

/// ボタンのレイヤー。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Normal,
    /// G-shift を押している間。
    GShift,
}

/// UI のボタンスロット (0..40) → (レイヤー, G1 から数えた番号)。
pub fn slot_button(slot: usize) -> Option<(Layer, usize)> {
    match slot {
        s if s < BUTTONS => Some((Layer::Normal, s)),
        s if s < SLOTS => Some((Layer::GShift, s - BUTTONS)),
        _ => None,
    }
}

/// LED の設定 (report の byte 1..6)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Led {
    pub effect: u8,
    pub color: Rgb,
    /// 呼吸/サイクルの周期 (秒)。
    pub duration_s: u8,
}

/// プロファイル report 1 枚 (生バイト、先頭は report id)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub bytes: [u8; REPORT_LEN],
}

impl Report {
    /// GET_FEATURE の応答を `profile` 番のプロファイルとして受け取る。
    pub fn parse(profile: u8, b: &[u8]) -> HubResult<Report> {
        let id = ID_PROFILE0 + profile;
        let bytes: [u8; REPORT_LEN] = b.try_into().map_err(|_| {
            HubError::Protocol(format!("report {id:#04x} の長さが {} B です", b.len()))
        })?;
        if bytes[0] != id {
            return Err(HubError::Protocol(format!(
                "report {id:#04x} のはずが {:#04x} でした",
                bytes[0]
            )));
        }
        Ok(Report { bytes })
    }

    /// レポートレートの保存値 v (Hz = 1000 / (v + 1))。
    pub fn rate_byte(&self) -> u8 {
        self.bytes[off::RATE]
    }
    pub fn set_rate_byte(&mut self, v: u8) {
        self.bytes[off::RATE] = v;
    }

    /// プロファイルを読み込んだときの DPI スロット (0 始まり)。保存値は 1 始まりで、
    /// 未使用のプロファイルに入っている 0 はスロット 0 として扱う。
    pub fn default_slot(&self) -> u8 {
        self.bytes[off::DEFAULT_SLOT]
            .saturating_sub(1)
            .min(DPI_SLOTS as u8 - 1)
    }
    pub fn set_default_slot(&mut self, slot: u8) {
        self.bytes[off::DEFAULT_SLOT] = slot + 1;
    }

    /// DPI スロットの保存値 (DPI / 50、0 = 無効)。
    pub fn dpi_slots(&self) -> [u8; DPI_SLOTS] {
        std::array::from_fn(|i| self.bytes[off::DPI + i])
    }

    /// 有効なスロット `(スロット番号, dpi)`。
    pub fn stages(&self) -> Vec<(usize, u32)> {
        self.dpi_slots()
            .into_iter()
            .enumerate()
            .filter(|&(_, v)| v != 0)
            .map(|(i, v)| (i, v as u32 * DPI_UNIT))
            .collect()
    }

    /// 先頭から詰めて書き、残りのスロットは 0 (無効) にする。
    pub fn set_stages(&mut self, dpis: &[u32]) -> HubResult<()> {
        if dpis.is_empty() || dpis.len() > DPI_SLOTS {
            return Err(HubError::Invalid(format!(
                "DPI ステージ数は 1–{DPI_SLOTS} 個です"
            )));
        }
        let vals = dpis
            .iter()
            .map(|&d| dpi_byte(d))
            .collect::<HubResult<Vec<u8>>>()?;
        for i in 0..DPI_SLOTS {
            self.bytes[off::DPI + i] = vals.get(i).copied().unwrap_or(0);
        }
        Ok(())
    }

    /// DPI シフト (押している間の DPI) の保存値 (DPI / 50、0 = なし)。プロファイルに 1 つだけで、
    /// DPI シフトを割り当てたボタンすべてが共有する。
    pub fn dpi_shift(&self) -> u8 {
        self.bytes[off::DPI_SHIFT]
    }
    pub fn set_dpi_shift(&mut self, v: u8) {
        self.bytes[off::DPI_SHIFT] = v;
    }

    fn button_offset(layer: Layer, i: usize) -> usize {
        let base = match layer {
            Layer::Normal => off::BUTTONS,
            Layer::GShift => off::GSHIFT_BUTTONS,
        };
        base + i * 3
    }

    /// ボタン割当 `[code, modifier, key]`。
    pub fn button(&self, layer: Layer, i: usize) -> [u8; 3] {
        let o = Self::button_offset(layer, i);
        [self.bytes[o], self.bytes[o + 1], self.bytes[o + 2]]
    }
    pub fn set_button(&mut self, layer: Layer, i: usize, rec: [u8; 3]) {
        let o = Self::button_offset(layer, i);
        self.bytes[o..o + 3].copy_from_slice(&rec);
    }

    pub fn led(&self) -> Led {
        let o = off::LED_RGB;
        Led {
            effect: self.bytes[off::LED_EFFECT],
            color: Rgb::new(self.bytes[o], self.bytes[o + 1], self.bytes[o + 2]),
            duration_s: self.bytes[off::LED_DURATION],
        }
    }
    /// LED を書く。G-shift 中の色も同じ色にそろえる (G HUB/LGS が書いた実機のプロファイルは
    /// 3 枚とも一致しており、libratbag も同じくそろえる)。
    pub fn set_led(&mut self, led: Led) {
        let rgb = [led.color.r, led.color.g, led.color.b];
        self.bytes[off::LED_RGB..off::LED_RGB + 3].copy_from_slice(&rgb);
        self.bytes[off::GSHIFT_RGB..off::GSHIFT_RGB + 3].copy_from_slice(&rgb);
        self.bytes[off::LED_EFFECT] = led.effect;
        self.bytes[off::LED_DURATION] = led.duration_s;
    }
}

/// DPI → 保存値。200..=8200 の 50 刻みだけ受け付ける。
fn dpi_byte(dpi: u32) -> HubResult<u8> {
    if (DPI_MIN..=DPI_MAX).contains(&dpi) && dpi.is_multiple_of(DPI_UNIT) {
        Ok((dpi / DPI_UNIT) as u8)
    } else {
        Err(HubError::Invalid(format!(
            "DPI {dpi} ({DPI_MIN}–{DPI_MAX}、{DPI_UNIT} 刻み)"
        )))
    }
}

/// レポートレートの保存値 (0..=7) → Hz。
fn rate_hz(v: u8) -> Option<i64> {
    (v < 8).then(|| 1000 / (v as i64 + 1))
}

fn rate_byte_of(hz: i64) -> Option<u8> {
    (0..8).find(|&v| rate_hz(v) == Some(hz))
}

// ==================================================================== ボタン割当

/// 割当 `[code, modifier, key]` の code ⇔ `ButtonAction`。表の外: code 0 はキーボード
/// (modifier = HID 修飾バイト、key = keyboard page usage。`00 00 00` は未割り当て)、
/// 0x15 (DPI シフト) は DPI 値がプロファイル側にあるので別に扱う。
const CODES: &[(u8, ButtonAction)] = &[
    (0x01, ButtonAction::Mouse(MouseFn::Left)),
    (0x02, ButtonAction::Mouse(MouseFn::Right)),
    (0x03, ButtonAction::Mouse(MouseFn::Middle)),
    (0x04, ButtonAction::Mouse(MouseFn::Back)),
    (0x05, ButtonAction::Mouse(MouseFn::Forward)),
    (0x11, ButtonAction::Dpi(DpiFn::Up)),
    (0x12, ButtonAction::Dpi(DpiFn::Down)),
    (0x13, ButtonAction::Dpi(DpiFn::Cycle)),
    (0x14, ButtonAction::ProfileCycle),
    (0x17, ButtonAction::GShift),
];
const CODE_KEY: u8 = 0x00;
const CODE_DPI_SHIFT: u8 = 0x15;

fn decode_typed(rec: [u8; 3], dpi_shift: u8) -> Option<ButtonAction> {
    match rec {
        [CODE_KEY, 0, 0] => Some(ButtonAction::Disabled),
        [CODE_KEY, mods, key] => Some(ButtonAction::Key(KeyStroke {
            mods,
            usage: key as u16,
        })),
        [CODE_DPI_SHIFT, ..] => Some(ButtonAction::Dpi(DpiFn::Shift(dpi_shift as u32 * DPI_UNIT))),
        [code, ..] => CODES
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, a)| a.clone()),
    }
}

/// 3 バイトの割当 → `ButtonAction` (`dpi_shift` はプロファイルの DPI シフト値)。
/// 型に直して書き戻すと元のバイト列にならないもの (未知の code・余計なバイト付き・
/// DPI シフト値が 0 のプロファイルの DPI シフト) は `Unsupported` で生バイトを持つ。
pub fn decode_button(rec: [u8; 3], dpi_shift: u8) -> ButtonAction {
    match decode_typed(rec, dpi_shift) {
        Some(a) if encode_button(&a).is_ok_and(|(r, _)| r == rec) => a,
        _ => ButtonAction::Unsupported {
            ty: rec[0],
            params: rec[1..].to_vec(),
        },
    }
}

/// `ButtonAction` → 3 バイトの割当と、DPI シフトのときだけ書き換えるプロファイルの DPI シフト値。
pub fn encode_button(a: &ButtonAction) -> HubResult<([u8; 3], Option<u8>)> {
    match a {
        ButtonAction::Disabled => Ok(([CODE_KEY, 0, 0], None)),
        ButtonAction::Key(k) => {
            let key = u8::try_from(k.usage)
                .map_err(|_| HubError::Invalid(format!("キー {:#06x}", k.usage)))?;
            Ok(([CODE_KEY, k.mods, key], None))
        }
        ButtonAction::Dpi(DpiFn::Shift(dpi)) => Ok(([CODE_DPI_SHIFT, 0, 0], Some(dpi_byte(*dpi)?))),
        ButtonAction::Unsupported { ty, params } => match params.as_slice() {
            &[m, k] => Ok(([*ty, m, k], None)),
            _ => Err(HubError::Invalid("割当の生データは 2 バイトです".into())),
        },
        a => CODES
            .iter()
            .find(|(_, x)| x == a)
            .map(|(c, _)| ([*c, 0, 0], None))
            .ok_or(HubError::Unsupported("この割り当て (G600)")),
    }
}

// ==================================================================== LED

/// LED の発光パターン (report の byte 4)。
pub mod led_effect {
    pub const SOLID: u8 = 0x00;
    pub const BREATHE: u8 = 0x01;
    pub const CYCLE: u8 = 0x02;
}

/// UI の速度目盛り (1..=SPEED_MAX、大きいほど速い) ⇔ 周期 (秒) = 16 − 速度。
pub const SPEED_MAX: u8 = 15;

fn speed_of(duration_s: u8) -> u8 {
    16 - duration_s.clamp(1, SPEED_MAX)
}

fn duration_of(speed: u8) -> u8 {
    16 - speed.clamp(1, SPEED_MAX)
}

/// LED → `LightingState`。消灯の設定は無いので、固定色 000000 を消灯として読む。
pub fn decode_led(led: Led) -> LightingState {
    LightingState {
        on: !(led.effect == led_effect::SOLID && led.color == Rgb::default()),
        effect: led.effect,
        color: led.color,
        brightness: 0,
        speed: speed_of(led.duration_s),
        direction: 0,
        per_key: BTreeMap::new(),
        zone_on: vec![],
        palette: vec![],
        palette_sel: 0,
        color_correction: None,
    }
}

/// `LightingState` → LED。消灯 = 固定色 000000。固定色では周期のバイトを書き換えない。
pub fn encode_led(cur: Led, s: &LightingState) -> HubResult<Led> {
    use led_effect::*;
    if !s.on {
        return Ok(Led {
            effect: SOLID,
            color: Rgb::default(),
            ..cur
        });
    }
    match s.effect {
        SOLID => Ok(Led {
            effect: SOLID,
            color: s.color,
            ..cur
        }),
        BREATHE | CYCLE => Ok(Led {
            effect: s.effect,
            color: s.color,
            duration_s: duration_of(s.speed),
        }),
        _ => Err(HubError::Unsupported("この発光パターン (G600)")),
    }
}

// ==================================================================== caps・状態・変更

/// 物理ボタンの名前 (G1–G20)。
const BUTTON_NAMES: [&str; BUTTONS] = [
    "G1 左ボタン",
    "G2 右ボタン",
    "G3 ホイールクリック",
    "G4 ホイール左",
    "G5 ホイール右",
    "G6 薬指ボタン",
    "G7 ホイール後ろ (前)",
    "G8 ホイール後ろ (後)",
    "G9 サイド 1",
    "G10 サイド 2",
    "G11 サイド 3",
    "G12 サイド 4",
    "G13 サイド 5",
    "G14 サイド 6",
    "G15 サイド 7",
    "G16 サイド 8",
    "G17 サイド 9",
    "G18 サイド 10",
    "G19 サイド 11",
    "G20 サイド 12",
];

/// G600 の機能 (固定)。
pub fn caps() -> Capabilities {
    use section::*;
    let mut c = Capabilities::empty();
    let rates = (0..8u8)
        .rev()
        .filter_map(rate_hz)
        .map(|hz| {
            let label = if hz == 1000 {
                "1K".to_string()
            } else {
                hz.to_string()
            };
            ChoiceOpt::new(hz, label)
        })
        .collect();
    c.settings.push(
        SettingSpec::choice("polling", PERFORMANCE, "ポーリングレート", rates)
            .help("マウスの報告頻度 (Hz)。現在のプロファイルに保存します"),
    );
    c.settings.push(
        SettingSpec::choice(
            onboard_mode::ID,
            SYSTEM,
            "動作モード",
            vec![
                ChoiceOpt::new(onboard_mode::ONBOARD, "オンボード (本体の割り当て)"),
                ChoiceOpt::new(onboard_mode::HOST, "ホスト (G HUB が制御)"),
            ],
        )
        .help(
            "ホストのあいだ G9–G20 などのキー割り当ては G HUB が処理するので、\
             G HUB を閉じていると反応しません。このアプリだけで使うならオンボードにします",
        ),
    );
    c.mouse = Some(MouseCaps {
        dpi_min: DPI_MIN,
        dpi_max: DPI_MAX,
        dpi_step: DPI_UNIT,
        min_stages: 1,
        max_stages: DPI_SLOTS,
        xy_split: false,
        stage_colors: false,
        stage_toggle: false,
        buttons: BUTTON_NAMES
            .iter()
            .map(|n| n.to_string())
            .chain(BUTTON_NAMES.iter().map(|n| format!("G-shift + {n}")))
            .map(|name| ButtonSlot { name })
            .collect(),
        button_kinds: vec![
            ButtonActionKind::Disabled,
            ButtonActionKind::Mouse,
            ButtonActionKind::Dpi,
            ButtonActionKind::Key,
            ButtonActionKind::ProfileCycle,
            ButtonActionKind::GShift,
        ],
        require_left_click: true,
        macros: None,
        live_buttons: vec![],
        adaptive_dpi: None,
    });
    c.profiles = Some(ProfileCaps {
        count: PROFILES,
        renamable: false,
    });
    c.lighting = vec![LightArea {
        id: 0,
        name: "ライト".into(),
        effects: vec![
            LightEffect::new(led_effect::SOLID, "固定色")
                .color()
                .still(),
            LightEffect::new(led_effect::BREATHE, "呼吸").color(),
            LightEffect::new(led_effect::CYCLE, "カラーサイクル"),
        ],
        brightness_max: 0,
        speed_max: SPEED_MAX,
        directions: vec![],
        switchable: true,
        zones: vec![],
        per_key: false,
        direct_drive: false,
        live_readback: false,
    }];
    c
}

/// 現在のプロファイル (`act.profile` 番の `rep`) → `DeviceState`。
pub fn state_of(act: Active, rep: &Report) -> DeviceState {
    let mut settings = BTreeMap::new();
    if let Some(hz) = rate_hz(rep.rate_byte()) {
        settings.insert("polling".to_string(), SettingValue::Choice(hz));
    }
    let mode = if act.host {
        onboard_mode::HOST
    } else {
        onboard_mode::ONBOARD
    };
    settings.insert(onboard_mode::ID.to_string(), SettingValue::Choice(mode));
    let stages = rep.stages();
    let pos = |slot: u8| stages.iter().position(|&(s, _)| s == slot as usize);
    let active_stage = pos(act.slot)
        .or_else(|| pos(rep.default_slot()))
        .unwrap_or(0);
    let shift = rep.dpi_shift();
    let buttons = [Layer::Normal, Layer::GShift]
        .into_iter()
        .flat_map(|l| (0..BUTTONS).map(move |i| decode_button(rep.button(l, i), shift)))
        .collect();
    DeviceState {
        profile: ProfileState {
            active: act.profile,
            names: vec![String::new(); PROFILES as usize],
        },
        settings,
        mouse: Some(MouseState {
            stages: stages
                .iter()
                .map(|&(_, x)| DpiStage {
                    x,
                    y: None,
                    color: Rgb::default(),
                    enabled: true,
                })
                .collect(),
            active_stage,
            buttons,
            macros: vec![],
            adaptive: None,
        }),
        keyboard: None,
        lighting: BTreeMap::from([(0, decode_led(rep.led()))]),
        peq: None,
    }
}

/// 変更 1 件を現在のプロファイル `rep` に当てる。返り値は書き込み後に有効にする DPI スロット
/// (プロファイルを書いたら libratbag と同じく現在のスロットを送り直す)。
fn apply_to(rep: &mut Report, act: Active, change: &Change) -> HubResult<u8> {
    match change {
        Change::Setting { id, value } if id == "polling" => {
            let hz = value.as_choice();
            let v = rate_byte_of(hz)
                .ok_or_else(|| HubError::Invalid(format!("ポーリングレート {hz}Hz")))?;
            rep.set_rate_byte(v);
            Ok(act.slot)
        }
        Change::DpiStages { stages, active } => {
            let dpis: Vec<u32> = stages.iter().map(|s| s.x).collect();
            rep.set_stages(&dpis)?;
            let slot = (*active).min(dpis.len() - 1) as u8;
            rep.set_default_slot(slot);
            Ok(slot)
        }
        Change::ActiveStage(a) => {
            let (slot, _) = *rep
                .stages()
                .get(*a)
                .ok_or_else(|| HubError::Invalid(format!("DPI ステージ {a}")))?;
            rep.set_default_slot(slot as u8);
            Ok(slot as u8)
        }
        Change::Button { slot, action } => {
            let (layer, i) =
                slot_button(*slot).ok_or_else(|| HubError::Invalid(format!("ボタン {slot}")))?;
            let (rec, shift) = encode_button(action)?;
            rep.set_button(layer, i, rec);
            if let Some(v) = shift {
                rep.set_dpi_shift(v);
            }
            Ok(act.slot)
        }
        Change::Lighting { area: 0, state } => {
            rep.set_led(encode_led(rep.led(), state)?);
            Ok(act.slot)
        }
        Change::Lighting { area, .. } => Err(HubError::Invalid(format!("ライト {area}"))),
        Change::Setting { .. } => Err(HubError::Unsupported("この設定 (G600)")),
        _ => Err(HubError::Unsupported("この変更 (G600)")),
    }
}

// ==================================================================== ドライバ

/// プロファイル report を SET_FEATURE してから、次の要求を送ってよくなるまでの時間。
/// G600 は受け取った report を裏でフラッシュへ書き、その間に GET_FEATURE が来ると
/// 応答を組み立てるバッファで書きかけのデータが 1 バイトずれ、ずれたまま保存される
/// (実機: 250 ms 後の GET で byte 79 以降がずれ、500 ms・1000 ms 後は無事)。余裕を見て 1 秒。
const SETTLE: Duration = Duration::from_millis(1000);

/// HID ハンドルと、次の要求を送ってよい時刻 (プロファイル書き込み直後の待ち)。
struct Link {
    dev: hidapi::HidDevice,
    quiet_until: Instant,
}

impl Link {
    fn wait_quiet(&self) {
        let left = self.quiet_until.saturating_duration_since(Instant::now());
        if !left.is_zero() {
            std::thread::sleep(left);
        }
    }
}

pub struct G600Driver {
    link: Mutex<Link>,
    info: DeviceInfo,
    /// 最後の `read` で読んだ 0xF0 の値 (`poll_changed` の比較元)。
    seen: Mutex<Option<u8>>,
}

/// ドライバを作る (I/O はしない。有線なので休眠の扱いも無い)。
pub fn open(dev: hidapi::HidDevice, info: DeviceInfo) -> G600Driver {
    G600Driver {
        link: Mutex::new(Link {
            dev,
            quiet_until: Instant::now(),
        }),
        info: DeviceInfo {
            supported: true,
            ..info
        },
        seen: Mutex::new(None),
    }
}

impl G600Driver {
    /// GET_FEATURE (`len` は report id を含む長さ)。短い応答は応答エラー。
    /// 直前のプロファイル書き込みがフラッシュに収まるまで待ってから送る。
    fn get(&self, id: u8, len: usize) -> HubResult<Vec<u8>> {
        let mut buf = vec![0u8; len];
        buf[0] = id;
        let link = lock(&self.link);
        link.wait_quiet();
        let n = link
            .dev
            .get_feature_report(&mut buf)
            .map_err(|e| HubError::Io(e.to_string()))?;
        if n < len {
            return Err(HubError::Protocol(format!(
                "report {id:#04x} が短すぎます ({n}/{len} B)"
            )));
        }
        Ok(buf)
    }

    /// SET_FEATURE (先頭は report id)。プロファイル report なら、書き終わるまで次の要求を止める。
    fn set(&self, data: &[u8]) -> HubResult<()> {
        let mut link = lock(&self.link);
        link.wait_quiet();
        link.dev
            .send_feature_report(data)
            .map_err(|e| HubError::Io(e.to_string()))?;
        if data.len() == REPORT_LEN {
            link.quiet_until = Instant::now() + SETTLE;
        }
        Ok(())
    }

    fn active(&self) -> HubResult<Active> {
        Active::parse(&self.get(ID_ACTIVE, ACTIVE_LEN)?)
    }

    /// DPI スロットを切り替える (モードは `host` のまま)。
    fn set_slot(&self, slot: u8, host: bool) -> HubResult<()> {
        slot_commands(slot, host).iter().try_for_each(|c| self.set(c))
    }

    fn report(&self, profile: u8) -> HubResult<Report> {
        Report::parse(profile, &self.get(ID_PROFILE0 + profile, REPORT_LEN)?)
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl DeviceDriver for G600Driver {
    fn info(&self) -> DeviceInfo {
        self.info.clone()
    }

    fn caps(&self) -> Capabilities {
        caps()
    }

    fn read(&self) -> HubResult<DeviceState> {
        let raw = self.get(ID_ACTIVE, ACTIVE_LEN)?;
        let act = Active::parse(&raw)?;
        let st = state_of(act, &self.report(act.profile)?);
        *lock(&self.seen) = Some(raw[1]);
        Ok(st)
    }

    /// 0xF0 (モード・プロファイル・DPI スロット) が前回の `read` から変わったか。
    fn poll_changed(&self) -> HubResult<bool> {
        let now = self.get(ID_ACTIVE, ACTIVE_LEN)?[1];
        Ok(lock(&self.seen).is_some_and(|seen| seen != now))
    }

    fn apply(&self, change: &Change) -> HubResult<()> {
        let act = self.active()?;
        match change {
            Change::Profile(p) => {
                if *p >= PROFILES {
                    return Err(HubError::Invalid(format!("プロファイル {p}")));
                }
                self.set(&profile_command(*p))?;
                // 切り替え先の既定 DPI スロットを有効にする (libratbag と同じ)。
                return self.set_slot(self.report(*p)?.default_slot(), act.host);
            }
            Change::Setting { id, value } if id == onboard_mode::ID => {
                return match value.as_choice() {
                    onboard_mode::ONBOARD => self.set(&slot_command(act.slot)),
                    onboard_mode::HOST => self.set(&HOST_COMMAND),
                    v => Err(HubError::Invalid(format!("動作モード {v}"))),
                };
            }
            _ => {}
        }
        // 毎回実機から読み直し、現在のプロファイル 1 枚を丸ごと書き戻す。
        let mut rep = self.report(act.profile)?;
        let slot = apply_to(&mut rep, act, change)?;
        self.set(&rep.bytes)?;
        self.set_slot(slot, act.host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 実機 G600 の GET_FEATURE 応答 (2026-11-29、`g600probe` の出力そのまま)。
    const F3: &str = "
        000: f3 00 00 00 00 04 00 00 00 00 00 00 00 01 10 18
        010: 20 40 00 00 00 00 00 00 00 00 00 00 00 00 00 01
        020: 00 00 02 00 00 03 00 00 04 00 00 05 00 00 17 00
        030: 00 13 00 00 14 00 00 00 00 1e 00 00 1f 00 00 20
        040: 00 00 21 00 00 22 00 00 23 00 00 24 00 00 25 00
        050: 00 26 00 00 27 00 00 2d 00 00 2e 00 00 00 01 00
        060: 00 02 00 00 03 00 00 04 00 00 05 00 00 17 00 00
        070: 13 00 00 14 00 00 00 01 1e 00 01 1f 00 01 20 00
        080: 01 21 00 01 22 00 01 23 00 01 24 00 01 25 00 01
        090: 26 00 01 27 00 01 2d 00 01 2e";
    /// 0xF4 (0xF5 は先頭の id 以外同じ)。
    const F4: &str = "
        000: f4 00 ff ff 00 04 00 00 00 00 00 00 00 00 18 00
        010: 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01
        020: 00 00 02 00 00 03 00 00 04 00 00 05 00 00 17 00
        030: 00 13 00 00 14 00 00 00 00 1e 00 00 1f 00 00 20
        040: 00 00 21 00 00 22 00 00 23 00 00 24 00 00 25 00
        050: 00 26 00 00 27 00 00 2d 00 00 2e 00 ff ff 01 00
        060: 00 02 00 00 03 00 00 04 00 00 05 00 00 17 00 00
        070: 13 00 00 14 00 00 00 01 1e 00 01 1f 00 01 20 00
        080: 01 21 00 01 22 00 01 23 00 01 24 00 01 25 00 01
        090: 26 00 01 27 00 01 2d 00 01 2e";

    fn dump(s: &str) -> Vec<u8> {
        s.split_whitespace()
            .filter(|t| !t.ends_with(':'))
            .map(|t| u8::from_str_radix(t, 16).unwrap())
            .collect()
    }

    /// 実機のプロファイル `profile` (0 = 0xF3、1/2 = 0xF4/0xF5)。
    fn measured(profile: u8) -> Report {
        let mut b = dump(if profile == 0 { F3 } else { F4 });
        b[0] = ID_PROFILE0 + profile;
        Report::parse(profile, &b).unwrap()
    }

    /// `a` と `b` で値が違うバイトの位置。
    fn changed(a: &Report, b: &Report) -> Vec<usize> {
        (0..REPORT_LEN)
            .filter(|&i| a.bytes[i] != b.bytes[i])
            .collect()
    }

    const ACT0: Active = Active {
        profile: 0,
        slot: 0,
        host: false,
    };

    /// 実機プロファイルの 1 レイヤー分: G9–G20 は 1–0・-・= (G-shift 側は `mods` 付き)。
    fn measured_layer(mods: u8) -> Vec<ButtonAction> {
        use ButtonAction::*;
        let mut v = vec![
            Mouse(MouseFn::Left),
            Mouse(MouseFn::Right),
            Mouse(MouseFn::Middle),
            Mouse(MouseFn::Back),
            Mouse(MouseFn::Forward),
            GShift,
            Dpi(DpiFn::Cycle),
            ProfileCycle,
        ];
        v.extend(
            (0x1Eu16..=0x27)
                .chain([0x2D, 0x2E])
                .map(|usage| Key(KeyStroke { mods, usage })),
        );
        v
    }

    #[test]
    fn active_report_parses_and_commands_encode() {
        assert_eq!(
            Active::parse(&[0xF0, 0x19, 0x00, 0x00]).unwrap(),
            Active {
                profile: 1,
                slot: 0,
                host: true,
            }
        );
        assert_eq!(
            Active::parse(&[0xF0, 0x25, 0, 0]).unwrap(),
            Active {
                profile: 2,
                slot: 2,
                host: true,
            }
        );
        assert!(
            Active::parse(&[0xF0, 0x30, 0, 0]).is_err(),
            "プロファイル 3"
        );
        assert!(Active::parse(&[0xF3, 0x19, 0, 0]).is_err(), "id 違い");
        assert!(Active::parse(&[0xF0]).is_err(), "短い");
        assert_eq!(slot_commands(3, false), vec![[0xF0, 0x46, 0, 0]]);
        assert_eq!(
            slot_commands(1, true),
            vec![[0xF0, 0x42, 0, 0], [0xF0, 0x41, 0, 0]],
            "ホストモードは 0x41 で戻す"
        );
        assert_eq!(profile_command(2), [0xF0, 0xA0, 0, 0]);
    }

    #[test]
    fn report_parse_checks_length_and_id() {
        let b = dump(F3);
        assert!(Report::parse(0, &b).is_ok());
        assert!(Report::parse(1, &b).is_err(), "0xF4 として受けた 0xF3");
        assert!(Report::parse(0, &b[..100]).is_err());
    }

    #[test]
    fn measured_profile_0_decodes() {
        let rep = measured(0);
        assert_eq!(rep.default_slot(), 0);
        assert_eq!(rep.dpi_shift(), 0);
        let st = state_of(ACT0, &rep);
        assert_eq!(st.profile.active, 0);
        assert_eq!(
            st.settings.get("polling"),
            Some(&SettingValue::Choice(1000))
        );
        let m = st.mouse.as_ref().unwrap();
        let dpis: Vec<u32> = m.stages.iter().map(|s| s.x).collect();
        assert_eq!(dpis, vec![800, 1200, 1600, 3200]);
        assert_eq!(m.active_stage, 0);
        let mut want = measured_layer(0);
        want.extend(measured_layer(mods::LCTRL));
        assert_eq!(m.buttons, want);
        // 固定色 000000 = 消灯。周期 4 秒 → 速度 12。
        let l = &st.lighting[&0];
        assert!(!l.on);
        assert_eq!(
            (l.effect, l.color, l.speed),
            (led_effect::SOLID, Rgb::default(), 12)
        );
    }

    #[test]
    fn measured_profiles_1_and_2_decode() {
        for p in [1, 2] {
            let rep = measured(p);
            assert_eq!(rep.bytes[0], ID_PROFILE0 + p);
            // 既定スロットの保存値 0 はスロット 0。
            assert_eq!(rep.default_slot(), 0);
            let st = state_of(
                Active {
                    profile: p,
                    slot: 0,
                    host: false,
                },
                &rep,
            );
            assert_eq!(st.profile.active, p);
            assert_eq!(
                st.settings.get("polling"),
                Some(&SettingValue::Choice(1000))
            );
            let m = st.mouse.as_ref().unwrap();
            assert_eq!(m.stages.iter().map(|s| s.x).collect::<Vec<_>>(), vec![1200]);
            assert_eq!(m.active_stage, 0);
            let l = &st.lighting[&0];
            assert!(l.on);
            assert_eq!(l.effect, led_effect::SOLID);
            assert_eq!(l.color, Rgb::hex(0x00ffff));
            // G-shift 中の色も LED と同じ (G HUB が書いたまま)。
            assert_eq!(
                rep.bytes[off::GSHIFT_RGB..off::GSHIFT_RGB + 3],
                [0x00, 0xff, 0xff]
            );
        }
    }

    #[test]
    fn active_stage_falls_back_to_the_default_slot() {
        let mut rep = measured(0);
        rep.set_stages(&[800, 1600]).unwrap();
        rep.set_default_slot(1);
        // 0xF0 のスロット 3 は無効なスロット → 既定スロット 1 (= 2 番目のステージ)。
        let st = state_of(
            Active {
                profile: 0,
                slot: 3,
                host: false,
            },
            &rep,
        );
        assert_eq!(st.mouse.unwrap().active_stage, 1);
    }

    #[test]
    fn every_measured_button_round_trips_byte_for_byte() {
        let mut samples: Vec<([u8; 3], u8)> = vec![];
        for p in 0..PROFILES {
            let rep = measured(p);
            for layer in [Layer::Normal, Layer::GShift] {
                for i in 0..BUTTONS {
                    samples.push((rep.button(layer, i), rep.dpi_shift()));
                }
            }
        }
        assert_eq!(samples.len(), 120);
        samples.extend([
            ([0x00, 0x00, 0x00], 0),  // 未割り当て
            ([0x00, 0x05, 0x00], 0),  // 修飾のみ (Ctrl+Alt)
            ([0x11, 0x00, 0x00], 0),  // DPI+
            ([0x12, 0x00, 0x00], 0),  // DPI−
            ([0x15, 0x00, 0x00], 16), // DPI シフト 800
            ([0x15, 0x00, 0x00], 0),  // DPI シフト値なし
            ([0x15, 0x00, 0x00], 2),  // 範囲外の DPI シフト値 (100)
            ([0x16, 0x00, 0x00], 0),  // 未知の code
            ([0x01, 0x00, 0x04], 0),  // 余計なバイト付き
        ]);
        for (rec, shift) in samples {
            let a = decode_button(rec, shift);
            assert_eq!(encode_button(&a).unwrap().0, rec, "{rec:02x?} → {a:?}");
        }
        assert_eq!(
            decode_button([0x15, 0, 0], 16),
            ButtonAction::Dpi(DpiFn::Shift(800))
        );
        assert_eq!(
            decode_button([0x15, 0, 0], 0),
            ButtonAction::Unsupported {
                ty: 0x15,
                params: vec![0, 0]
            }
        );
        assert_eq!(decode_button([0x00, 0x00, 0x00], 0), ButtonAction::Disabled);
    }

    #[test]
    fn dpi_shift_encodes_code_and_profile_byte() {
        assert_eq!(
            encode_button(&ButtonAction::Dpi(DpiFn::Shift(800))).unwrap(),
            ([0x15, 0, 0], Some(16))
        );
        let orig = measured(0);
        let mut rep = orig.clone();
        let change = Change::Button {
            slot: 6,
            action: ButtonAction::Dpi(DpiFn::Shift(800)),
        };
        assert_eq!(apply_to(&mut rep, ACT0, &change).unwrap(), 0);
        // G7 の割当 (31 + 6×3) と DPI シフト値 (12) だけが変わる。
        assert_eq!(changed(&orig, &rep), vec![off::DPI_SHIFT, 49]);
        assert_eq!(rep.dpi_shift(), 16);
        assert_eq!(rep.button(Layer::Normal, 6), [0x15, 0, 0]);
        for bad in [150, 825, 8250] {
            assert!(encode_button(&ButtonAction::Dpi(DpiFn::Shift(bad))).is_err());
        }
    }

    #[test]
    fn unsupported_actions_are_rejected() {
        use ButtonAction::*;
        assert!(matches!(
            encode_button(&Key(KeyStroke {
                mods: 0,
                usage: 0x100
            })),
            Err(HubError::Invalid(_))
        ));
        for a in [
            Media(MediaFn::Mute),
            Fire {
                button: MouseFn::Left,
                count: 2,
                interval_ms: 30,
            },
            Macro {
                slot: 0,
                run: MacroRun::Times(1),
            },
            PollingCycle,
            ScrollModeToggle,
            Mouse(MouseFn::ScrollUp),
        ] {
            assert!(
                matches!(encode_button(&a), Err(HubError::Unsupported(_))),
                "{a:?}"
            );
        }
    }

    #[test]
    fn editing_dpi_changes_only_dpi_bytes() {
        let orig = measured(0);
        let mut rep = orig.clone();
        let stage = |x| DpiStage {
            x,
            y: None,
            color: Rgb::default(),
            enabled: true,
        };
        let change = Change::DpiStages {
            stages: vec![stage(400), stage(8200)],
            active: 1,
        };
        assert_eq!(apply_to(&mut rep, ACT0, &change).unwrap(), 1);
        for i in changed(&orig, &rep) {
            assert!(
                i == off::DEFAULT_SLOT || (off::DPI..off::DPI + DPI_SLOTS).contains(&i),
                "byte {i} が変わった"
            );
        }
        assert_eq!(rep.dpi_slots(), [8, 164, 0, 0]);
        assert_eq!(rep.bytes[off::DEFAULT_SLOT], 2, "既定スロットは 1 始まり");
        for bad in [vec![], vec![800; 5], vec![8250], vec![425]] {
            let change = Change::DpiStages {
                stages: bad.into_iter().map(stage).collect(),
                active: 0,
            };
            assert!(apply_to(&mut rep.clone(), ACT0, &change).is_err());
        }
    }

    #[test]
    fn active_stage_sets_the_default_slot() {
        let orig = measured(0);
        let mut rep = orig.clone();
        assert_eq!(
            apply_to(&mut rep, ACT0, &Change::ActiveStage(2)).unwrap(),
            2
        );
        assert_eq!(changed(&orig, &rep), vec![off::DEFAULT_SLOT]);
        assert_eq!(rep.bytes[off::DEFAULT_SLOT], 3);
        assert!(apply_to(&mut rep, ACT0, &Change::ActiveStage(4)).is_err());
    }

    #[test]
    fn editing_a_button_changes_only_its_record() {
        let orig = measured(0);
        let mut rep = orig.clone();
        // スロット 25 = G-shift + G6。
        let change = Change::Button {
            slot: 25,
            action: ButtonAction::Key(KeyStroke {
                mods: mods::LSHIFT,
                usage: 0x04,
            }),
        };
        let act = Active {
            profile: 0,
            slot: 2,
            host: false,
        };
        assert_eq!(
            apply_to(&mut rep, act, &change).unwrap(),
            2,
            "スロットは今のまま"
        );
        let at = off::GSHIFT_BUTTONS + 5 * 3;
        assert_eq!(changed(&orig, &rep), vec![at, at + 1, at + 2]);
        assert_eq!(rep.button(Layer::GShift, 5), [0x00, 0x02, 0x04]);
        let bad = Change::Button {
            slot: SLOTS,
            action: ButtonAction::Disabled,
        };
        assert!(apply_to(&mut rep, act, &bad).is_err());
    }

    #[test]
    fn editing_the_led_changes_only_led_and_gshift_color() {
        let orig = measured(0);
        let mut rep = orig.clone();
        let mut st = decode_led(orig.led());
        st.on = true;
        st.effect = led_effect::BREATHE;
        st.color = Rgb::hex(0xff8000);
        st.speed = 13;
        let change = Change::Lighting { area: 0, state: st };
        apply_to(&mut rep, ACT0, &change).unwrap();
        let led_bytes = off::LED_RGB..=off::LED_DURATION;
        let gshift_rgb = off::GSHIFT_RGB..off::GSHIFT_RGB + 3;
        for i in changed(&orig, &rep) {
            assert!(
                led_bytes.contains(&i) || gshift_rgb.contains(&i),
                "byte {i} が変わった"
            );
        }
        assert_eq!(
            rep.led(),
            Led {
                effect: led_effect::BREATHE,
                color: Rgb::hex(0xff8000),
                duration_s: 3
            }
        );
        assert_eq!(rep.bytes[gshift_rgb.clone()], [0xff, 0x80, 0x00]);
        let back = decode_led(rep.led());
        assert!(back.on);
        assert_eq!(back.speed, 13);

        // 消灯 = 固定色 000000 (周期は触らない)。
        let mut off_state = back.clone();
        off_state.on = false;
        let off_change = Change::Lighting {
            area: 0,
            state: off_state,
        };
        apply_to(&mut rep, ACT0, &off_change).unwrap();
        assert_eq!(
            rep.led(),
            Led {
                effect: led_effect::SOLID,
                color: Rgb::default(),
                duration_s: 3
            }
        );
        assert!(!decode_led(rep.led()).on);
        assert_eq!(rep.bytes[gshift_rgb], [0, 0, 0]);

        let mut bad = back;
        bad.effect = 0x05;
        assert!(encode_led(rep.led(), &bad).is_err());
        let other_area = Change::Lighting {
            area: 1,
            state: decode_led(rep.led()),
        };
        assert!(apply_to(&mut rep, ACT0, &other_area).is_err());
    }

    #[test]
    fn led_speed_maps_to_duration() {
        assert_eq!(duration_of(SPEED_MAX), 1, "最速 = 1 秒");
        assert_eq!(duration_of(1), 15);
        assert_eq!(duration_of(0), 15);
        assert_eq!(speed_of(4), 12);
        assert_eq!(speed_of(0), SPEED_MAX);
        assert_eq!(speed_of(200), 1);
    }

    #[test]
    fn polling_writes_only_the_rate_byte() {
        let orig = measured(0);
        let mut rep = orig.clone();
        let set = |hz| Change::Setting {
            id: "polling".into(),
            value: SettingValue::Choice(hz),
        };
        apply_to(&mut rep, ACT0, &set(125)).unwrap();
        assert_eq!(changed(&orig, &rep), vec![off::RATE]);
        assert_eq!(rep.rate_byte(), 7);
        assert!(apply_to(&mut rep, ACT0, &set(300)).is_err());
        let other = Change::Setting {
            id: "lod".into(),
            value: SettingValue::Choice(1),
        };
        assert!(matches!(
            apply_to(&mut rep, ACT0, &other),
            Err(HubError::Unsupported(_))
        ));
        assert!(apply_to(&mut rep, ACT0, &Change::Profile(1)).is_err());
    }

    #[test]
    fn caps_declare_the_g600() {
        let c = caps();
        let SettingKind::Choice { options } = &c.setting("polling").unwrap().kind else {
            panic!("polling は選択肢");
        };
        let hz: Vec<i64> = options.iter().map(|o| o.value).collect();
        assert_eq!(hz, vec![125, 142, 166, 200, 250, 333, 500, 1000]);
        assert_eq!(options[7].label, "1K");
        let m = c.mouse.as_ref().unwrap();
        assert_eq!(
            (m.dpi_min, m.dpi_max, m.dpi_step, m.min_stages, m.max_stages),
            (200, 8200, 50, 1, 4)
        );
        assert_eq!(m.buttons.len(), SLOTS);
        assert_eq!(m.buttons[0].name, "G1 左ボタン");
        assert_eq!(m.buttons[19].name, "G20 サイド 12");
        assert_eq!(m.buttons[20].name, "G-shift + G1 左ボタン");
        assert!(m.button_kinds.contains(&ButtonActionKind::GShift));
        assert!(m.macros.is_none());
        assert_eq!(c.profiles.as_ref().map(|p| p.count), Some(3));
        assert_eq!(c.lighting.len(), 1);
        assert_eq!(c.lighting[0].brightness_max, 0, "明るさ調整なし");
        assert_eq!(c.lighting[0].speed_max, SPEED_MAX);
        assert!(!c.battery);
        assert!(c.setting(onboard_mode::ID).is_some());
    }

    #[test]
    fn host_mode_is_shown_as_the_onboard_mode_setting() {
        let rep = measured(0);
        let mode = |host| {
            let act = Active { host, ..ACT0 };
            state_of(act, &rep).settings[onboard_mode::ID].as_choice()
        };
        assert_eq!(mode(false), onboard_mode::ONBOARD);
        assert_eq!(mode(true), onboard_mode::HOST);
    }
}
