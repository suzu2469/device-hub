//! QMK VIA ドライバ (`DriverKind::Via`)。有線 USB の raw HID (FF60:61) で、
//! キーマップ (全層)・RGB Matrix (カスタム値チャネル 3)・動的マクロを読み書きする。
//!
//! - `keycode` … QMK キーコード ↔ `KeyAction` と割り当て候補 (純粋関数)
//! - `macros` … 動的マクロバッファ ↔ `MacroDef` (純粋関数)
//! - `link` … 32 B 生 HID の 1 往復とコマンド (`RawHid` で実機/偽キーボードを差し替える)
//! - `models` … 機種表 (配列・層の役割・照明・独自キー)
//!
//! 書き込みは keycode 単体 (0x05)・カスタム値 (0x07) + 保存 (0x09)・マクロバッファ (0x0F)
//! だけを使う。初期化系 (0x06 / 0x0A / 0x10)・ブートローダー (0x0B)・一括書き込み (0x13)
//! は送らない。プロトコルの出典と実機での確認範囲は docs/PROTOCOL_NOTES.md §8。
#[cfg(test)]
pub mod fake;
#[cfg(test)]
mod fixture_tests;
pub mod keycode;
pub mod link;
pub mod macros;
pub mod models;

use devhub_core::backend::*;
use devhub_core::model::*;
use keycode::{CatalogSpec, Dict};
use link::{kbval, rgb, Hid, Link, RawHid, CHUNK};
use models::ViaModel;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

/// 照明エリアの id (本体キーの RGB Matrix 1 つ)。
const AREA: u8 = 0;

/// 開いたときに本体から読んだ値。
#[derive(Clone, Copy, Debug)]
struct Board {
    dict: Dict,
    layers: u8,
    /// (スロット数, バッファ長 B)。読めない・無いなら None。
    macros: Option<(u8, u16)>,
}

/// RGB Matrix の生の値 (VIA のカスタム値そのまま)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RgbRaw {
    brightness: u8,
    effect: u8,
    speed: u8,
    hue: u8,
    sat: u8,
}

pub struct ViaDriver<T: RawHid> {
    info: DeviceInfo,
    model: &'static ViaModel,
    board: Board,
    caps: Capabilities,
    link: Mutex<Link<T>>,
    /// 消灯 (effect 0) 中に read が返すエフェクト = 最後に見た点灯中のエフェクト。
    /// VIA は消灯中のエフェクト番号を返さないので、点灯に戻すときの行き先をここで覚える。
    last_effect: Mutex<u8>,
}

/// 実機を開く。機種は registry の model (`info.model`) で機種表から引く。
pub fn open(dev: hidapi::HidDevice, info: DeviceInfo) -> HubResult<ViaDriver<Hid>> {
    let usb = dev.get_device_info().ok().map(|d| d.release_number());
    let mut drv = ViaDriver::new(Hid::new(dev), info)?;
    if let (Some(v), Some(fw)) = (usb, drv.info.firmware.as_mut()) {
        // bcdDevice (QMK の device_version) を先頭に添える: 0x0117 → 1.1.7。
        *fw = format!("{:x}.{:x}.{:x} · {fw}", v >> 8, (v >> 4) & 0xF, v & 0xF);
    }
    Ok(drv)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl<T: RawHid> ViaDriver<T> {
    /// プロトコル版・層数・マクロ領域を読んで caps を組み立てる。
    pub fn new(hid: T, mut info: DeviceInfo) -> HubResult<Self> {
        let model =
            models::find(&info.model).ok_or(HubError::NotImplemented("この VIA 機種の機種表"))?;
        let mut link = Link::new(hid);
        let protocol = link.protocol_version()?;
        let firmware = link.keyboard_value(kbval::FIRMWARE_VERSION).ok();
        let keycodes = if protocol >= 13 {
            link.keyboard_value(kbval::KEYCODES_VERSION).ok()
        } else {
            None
        };
        let dict = Dict::detect(protocol, keycodes);
        let layers = match link.layer_count() {
            Ok(n) if n > 0 => n.min(keycode::MAX_LAYERS),
            _ => model.layers_fallback,
        };
        // 未実装の版ではマクロ (書き込み) を宣言しない。
        let macros = if dict.writable() {
            match (link.macro_count(), link.macro_buffer_size()) {
                (Ok(n), Ok(size)) if n > 0 && size > 0 => Some((n.min(keycode::MAX_MACROS), size)),
                _ => None,
            }
        } else {
            None
        };
        let board = Board {
            dict,
            layers,
            macros,
        };
        info.firmware = Some(match firmware.filter(|&v| v != 0) {
            Some(v) => format!("VIA {protocol} (fw {v})"),
            None => format!("VIA {protocol}"),
        });
        Ok(Self {
            info,
            model,
            caps: build_caps(model, &board),
            board,
            link: Mutex::new(link),
            last_effect: Mutex::new(1),
        })
    }

    /// 全層のキーマップ (`[layer][layout index]`)。
    fn read_keymap(&self, link: &mut Link<T>) -> HubResult<Vec<Vec<KeyAction>>> {
        let (rows, cols) = (self.model.rows as usize, self.model.cols as usize);
        let layers = self.board.layers as usize;
        let raw = link.keymap_buffer(layers * rows * cols * 2)?;
        let layout = self.model.layout();
        Ok((0..layers)
            .map(|layer| {
                layout
                    .iter()
                    .map(|k| {
                        let (r, c) = models::matrix_pos(k.id);
                        let i = ((layer * rows + r as usize) * cols + c as usize) * 2;
                        keycode::decode(u16::from_be_bytes([raw[i], raw[i + 1]]), self.board.dict)
                    })
                    .collect()
            })
            .collect())
    }

    fn read_macros(&self, link: &mut Link<T>) -> HubResult<Vec<Option<MacroDef>>> {
        let Some((slots, size)) = self.board.macros else {
            return Ok(vec![]);
        };
        let buf = link.macro_buffer(size as usize)?;
        Ok(macros::split(&buf, slots)
            .iter()
            .enumerate()
            .map(|(i, b)| macros::to_def(i, b))
            .collect())
    }

    fn lighting_state(&self, raw: RgbRaw) -> LightingState {
        let mut last = lock(&self.last_effect);
        if raw.effect != 0 {
            *last = raw.effect;
        }
        LightingState {
            on: raw.effect != 0,
            effect: *last,
            color: hs_to_rgb(raw.hue, raw.sat),
            brightness: raw.brightness,
            speed: raw.speed,
            direction: 0,
            per_key: BTreeMap::new(),
            zone_on: vec![],
            palette: vec![],
            palette_sel: 0,
            color_correction: None,
        }
    }

    fn write_key(
        &self,
        link: &mut Link<T>,
        layer: u8,
        key: usize,
        action: &KeyAction,
    ) -> HubResult<()> {
        if layer >= self.board.layers {
            return Err(HubError::Invalid(format!(
                "レイヤー {layer} はありません (全 {} 層)",
                self.board.layers
            )));
        }
        let id = self
            .model
            .layout()
            .get(key)
            .map(|k| k.id)
            .ok_or_else(|| HubError::Invalid(format!("キー位置 {key}")))?;
        if let KeyAction::Macro(n) = action {
            if self.board.macros.is_none_or(|(slots, _)| *n >= slots) {
                return Err(HubError::Invalid(format!(
                    "マクロ {} はありません",
                    *n as u16 + 1
                )));
            }
        }
        let kc = keycode::encode(action, self.board.dict)?;
        let (row, col) = models::matrix_pos(id);
        link.set_keycode(layer, row, col, kc)?;
        Ok(())
    }

    /// 本体の今の値と比べ、変わった値だけ送ってから保存する。色は本体の値から作った
    /// RGB と同じなら送り直さない (RGB → 色相/彩度の丸めで色がずれていかないように)。
    fn write_lighting(&self, link: &mut Link<T>, s: &LightingState) -> HubResult<()> {
        let cur = read_rgb(link)?;
        let last_effect = self.model.effects.map_or(1, |e| e.len().saturating_sub(1)) as u8;
        let effect = if s.on {
            s.effect.clamp(1, last_effect.max(1))
        } else {
            0
        };
        let (hue, sat) = if hs_to_rgb(cur.hue, cur.sat) == s.color {
            (cur.hue, cur.sat)
        } else {
            rgb_to_hs(s.color)
        };
        let mut changed = false;
        for (id, now, want) in [
            (rgb::EFFECT, vec![cur.effect], vec![effect]),
            (rgb::BRIGHTNESS, vec![cur.brightness], vec![s.brightness]),
            (rgb::SPEED, vec![cur.speed], vec![s.speed]),
            (rgb::COLOR, vec![cur.hue, cur.sat], vec![hue, sat]),
        ] {
            if now != want {
                link.set_custom_value(rgb::CHANNEL, id, &want)?;
                changed = true;
            }
        }
        if changed {
            link.custom_save(rgb::CHANNEL)?;
        }
        if effect != 0 {
            *lock(&self.last_effect) = effect;
        }
        Ok(())
    }

    /// スロット 1 本を差し替える。バッファは全スロット共通なので、今の中身を読み、
    /// そのスロットだけ入れ替えて、変わった 28 B 単位だけを書く。書いている間は
    /// 最終バイトを 0xFF にしておく (QMK は最終バイトが 0 になるまで再生しない)。
    fn write_macro(
        &self,
        link: &mut Link<T>,
        slot: usize,
        def: Option<&MacroDef>,
    ) -> HubResult<()> {
        let Some((slots, size)) = self.board.macros else {
            return Err(HubError::Unsupported("マクロ"));
        };
        if slot >= slots as usize {
            return Err(HubError::Invalid(format!(
                "マクロ {} はありません",
                slot + 1
            )));
        }
        let bytes = match def {
            Some(d) => macros::encode(&d.events)?,
            None => vec![],
        };
        let size = size as usize;
        let old = link.macro_buffer(size)?;
        let mut parts = macros::split(&old, slots);
        parts[slot] = bytes;
        let new = macros::join(&parts, size)?;
        let changed: Vec<usize> = (0..size)
            .step_by(CHUNK)
            .filter(|&o| {
                let end = (o + CHUNK).min(size);
                new[o..end] != old[o..end]
            })
            .collect();
        if changed.is_empty() {
            return Ok(());
        }
        let last = (size - 1) as u16;
        link.set_macro_buffer(last, &[0xFF])?;
        for o in changed {
            link.set_macro_buffer(o as u16, &new[o..(o + CHUNK).min(size)])?;
        }
        link.set_macro_buffer(last, &[0])?;
        Ok(())
    }
}

fn read_rgb<T: RawHid>(link: &mut Link<T>) -> HubResult<RgbRaw> {
    let brightness = link.custom_value(rgb::CHANNEL, rgb::BRIGHTNESS, 1)?[0];
    let effect = link.custom_value(rgb::CHANNEL, rgb::EFFECT, 1)?[0];
    let speed = link.custom_value(rgb::CHANNEL, rgb::SPEED, 1)?[0];
    let color = link.custom_value(rgb::CHANNEL, rgb::COLOR, 2)?;
    Ok(RgbRaw {
        brightness,
        effect,
        speed,
        hue: color[0],
        sat: color[1],
    })
}

fn build_caps(model: &ViaModel, board: &Board) -> Capabilities {
    let writable = board.dict.writable();
    let lighting = match model.effects {
        // 照明のカスタム値はプロトコル 11 以降の形。読み書きを実装した版だけ出す。
        Some(effects) if writable => vec![light_area(effects)],
        _ => vec![],
    };
    Capabilities {
        keyboard: Some(KeyboardCaps {
            layout: model.layout(),
            layers: (0..board.layers).map(|i| model.layer_name(i)).collect(),
            catalog: keycode::catalog(&CatalogSpec {
                dict: board.dict,
                layers: board.layers,
                rgb_matrix: model.effects.is_some(),
                custom: model.custom,
            }),
            combos: writable,
            perf: None,
            advanced: vec![],
            macros: board.macros.map(|(slots, size)| MacroCaps {
                slots,
                // 1 イベント最大 3 B (押す/離す)、各スロットに区切り 1 B。
                max_events: ((size as usize).saturating_sub(slots as usize) / 3) as u16,
                max_delay_ms: macros::MAX_DELAY_MS,
                modes: vec![ChoiceOpt::new(0, "1 回実行")],
                repeat_modes: vec![],
                names: false,
                mouse_events: false,
            }),
        }),
        lighting,
        battery: false,
        ..Capabilities::empty()
    }
}

/// VIA のエフェクト一覧 → 照明エリア。0 (消灯) は ON/OFF スイッチで表す。
fn light_area(effects: &[&str]) -> LightArea {
    LightArea {
        id: AREA,
        name: "バックライト".into(),
        effects: effects
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, name)| {
                let e = LightEffect::new(i as u8, name).color();
                // QMK の 1 番は必ず単色 (速度を使わない)。
                if i == 1 {
                    e.still()
                } else {
                    e
                }
            })
            .collect(),
        brightness_max: 255,
        speed_max: 255,
        directions: vec![],
        switchable: true,
        zones: vec![],
        per_key: false,
        direct_drive: false,
        live_readback: false,
    }
}

/// QMK の色相・彩度 (各 0–255、明度は最大) → 表示用の RGB。
pub fn hs_to_rgb(h: u8, s: u8) -> Rgb {
    let hp = h as f32 * 6.0 / 256.0;
    let c = s as f32 / 255.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = 1.0 - c;
    let ch = |v: f32| ((v + m) * 255.0).round() as u8;
    Rgb::new(ch(r), ch(g), ch(b))
}

/// RGB → QMK の色相・彩度 (明度は捨てる — 明るさは別のカスタム値)。
pub fn rgb_to_hs(c: Rgb) -> (u8, u8) {
    let (r, g, b) = (c.r as f32, c.g as f32, c.b as f32);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    if d == 0.0 {
        return (0, 0);
    }
    let sector = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    let h = (sector * 256.0 / 6.0).round() as u32 % 256;
    (h as u8, (d / max * 255.0).round() as u8)
}

impl<T: RawHid> DeviceDriver for ViaDriver<T> {
    fn info(&self) -> DeviceInfo {
        self.info.clone()
    }

    fn caps(&self) -> Capabilities {
        self.caps.clone()
    }

    fn read(&self) -> HubResult<DeviceState> {
        let mut link = lock(&self.link);
        let keymap = self.read_keymap(&mut link)?;
        let mut lighting = BTreeMap::new();
        if !self.caps.lighting.is_empty() {
            let raw = read_rgb(&mut link)?;
            lighting.insert(AREA, self.lighting_state(raw));
        }
        let macros = self.read_macros(&mut link)?;
        Ok(DeviceState {
            profile: ProfileState::default(),
            settings: BTreeMap::new(),
            mouse: None,
            keyboard: Some(KeyboardState {
                keymap,
                perf: vec![],
                advanced: vec![],
                macros,
            }),
            lighting,
            peq: None,
        })
    }

    fn apply(&self, change: &Change) -> HubResult<()> {
        if !self.board.dict.writable() {
            return Err(HubError::NotImplemented(
                "この VIA プロトコル版での書き込み",
            ));
        }
        let mut link = lock(&self.link);
        match change {
            Change::KeyMap { layer, key, action } => {
                self.write_key(&mut link, *layer, *key, action)
            }
            Change::Lighting { area: AREA, state } if !self.caps.lighting.is_empty() => {
                self.write_lighting(&mut link, state)
            }
            Change::Macro { slot, def } => self.write_macro(&mut link, *slot, def.as_ref()),
            // VIA の初期化は全層まとめて (0x06) しかなく、使わない。
            Change::KeyMapReset { .. } => Err(HubError::Unsupported("レイヤーの初期化")),
            _ => Err(HubError::Unsupported("この設定")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Board as Fake, FakeVia};
    use super::*;
    use std::sync::{Arc, Mutex};

    fn info() -> DeviceInfo {
        DeviceInfo {
            id: DeviceId("hid:19f5:3255:test".into()),
            kind: DeviceKind::Keyboard,
            name: "NuPhy Air60 V2".into(),
            vendor: "NuPhy".into(),
            model: "nuphy-air60-v2".into(),
            vid: 0x19F5,
            pid: 0x3255,
            transport: Transport::Wired,
            firmware: None,
            dongle_firmware: None,
            serial: None,
            driver: DriverKind::Via,
            battery: None,
            supported: true,
            asleep: false,
            board_id: None,
        }
    }

    fn open_with(edit: impl FnOnce(&mut Fake)) -> (ViaDriver<FakeVia>, Arc<Mutex<Fake>>) {
        let (fake, kb) = FakeVia::air60();
        edit(&mut kb.lock().unwrap());
        let drv = ViaDriver::new(fake, info()).expect("open");
        kb.lock().unwrap().log.clear();
        (drv, kb)
    }

    /// matrix (row, col) のキーの layout index。
    fn key_at(d: &ViaDriver<FakeVia>, row: u8, col: u8) -> usize {
        d.caps()
            .keyboard
            .unwrap()
            .layout
            .iter()
            .position(|k| models::matrix_pos(k.id) == (row, col))
            .unwrap()
    }

    fn kb_state(d: &ViaDriver<FakeVia>) -> (KeyboardState, LightingState) {
        let s = d.read().expect("read");
        (s.keyboard.unwrap(), s.lighting[&AREA].clone())
    }

    fn sent_commands(kb: &Arc<Mutex<Fake>>) -> Vec<u8> {
        kb.lock().unwrap().log.iter().map(|r| r[0]).collect()
    }

    #[test]
    fn open_builds_caps_from_the_board() {
        let (d, _) = open_with(|_| {});
        assert_eq!(d.info().firmware.as_deref(), Some("VIA 12"));
        let c = d.caps();
        let k = c.keyboard.as_ref().unwrap();
        assert_eq!(k.layout.len(), 64);
        assert_eq!(k.layers.len(), 8);
        assert_eq!(k.layers[3], "L3 Win");
        assert!(k.combos);
        assert_eq!(k.macros.as_ref().unwrap().slots, 16);
        assert_eq!(k.code_label(0x7827).map(|l| l.0), Some("明るさ +"));
        assert_eq!(
            k.code_label(0x7E13).map(|l| l.0),
            Some("工場出荷時に戻す (長押し)")
        );
        assert_eq!(k.code_label(0x7E00), None, "RF DFU は候補に出さない");
        assert!(k.perf.is_none() && k.advanced.is_empty());
        let area = &c.lighting[0];
        assert_eq!(area.effects.len(), 40);
        assert_eq!(area.effects[0].id, 1);
        assert!(!area.effects[0].speed, "単色は速度なし");
        assert!(area.switchable && area.brightness_max == 255 && !area.per_key);
        assert!(!c.battery);
    }

    #[test]
    fn read_returns_the_keymap_lighting_and_macros_of_the_board() {
        let (d, _) = open_with(|b| {
            b.set_key(0, 0, 0, 0x0029); // Esc
            b.set_key(0, 5, 10, 0x5221); // Fn = MO(1)
            b.set_key(1, 1, 1, 0x0A1E); // LSFT(LGUI(KC_1))
            b.set_key(2, 2, 14, 0x7701); // Del = マクロ 2
            b.set_key(1, 0, 0, 0x0000); // 無効
            let rgb = b.rgb.as_mut().unwrap();
            (rgb.mode, rgb.speed, rgb.hue, rgb.sat, rgb.val) = (22, 200, 85, 255, 196);
            b.macros = macros::join(
                &[
                    b"hi".to_vec(),
                    vec![],
                    vec![1, 1, 0x06, 1, 4, b'5', b'0', b'|'],
                ],
                512,
            )
            .unwrap();
        });
        let (k, l) = kb_state(&d);
        assert_eq!(k.keymap.len(), 8);
        assert_eq!(k.keymap[0][key_at(&d, 0, 0)], KeyAction::Code(0x29));
        assert_eq!(k.keymap[0][key_at(&d, 5, 10)], KeyAction::Code(0x5221));
        assert_eq!(
            k.keymap[1][key_at(&d, 1, 1)],
            KeyAction::Combo {
                mods: mods::LSHIFT | mods::LGUI,
                code: 0x1E
            }
        );
        assert_eq!(k.keymap[2][key_at(&d, 2, 14)], KeyAction::Macro(1));
        assert_eq!(k.keymap[1][key_at(&d, 0, 0)], KeyAction::None);
        assert_eq!(k.keymap[3][key_at(&d, 0, 0)], KeyAction::Transparent);
        // 照明: 本体の値そのまま (明度は 0–255 に引き伸ばされた値)。
        assert!(l.on);
        assert_eq!((l.effect, l.speed, l.brightness), (22, 200, 255));
        assert_eq!(l.color, hs_to_rgb(85, 255));
        // マクロ: 16 スロット、空は None。
        assert_eq!(k.macros.len(), 16);
        assert_eq!(k.macros[0].as_ref().unwrap().events.len(), 4); // "hi"
        assert!(k.macros[1].is_none());
        let m2 = k.macros[2].as_ref().unwrap();
        assert_eq!(m2.events.len(), 2);
        assert_eq!(m2.events[1].delay_ms, 50);
    }

    #[test]
    fn a_key_change_lands_on_the_board_and_reads_back() {
        let (d, kb) = open_with(|_| {});
        let esc = key_at(&d, 0, 0);
        let f13 = KeyAction::Code(0x68);
        d.apply(&Change::KeyMap {
            layer: 7,
            key: esc,
            action: f13,
        })
        .unwrap();
        assert_eq!(kb.lock().unwrap().key(7, 0, 0), 0x0068);
        // 1 往復: [0x05, layer, row, col, hi, lo]。
        assert_eq!(
            &kb.lock().unwrap().log[0][..6],
            &[0x05, 7, 0, 0, 0x00, 0x68]
        );
        assert_eq!(kb_state(&d).0.keymap[7][esc], f13);
        // 組み合わせ・マクロ・透過も本体の QMK キーコードとして届く。
        let del = key_at(&d, 2, 14);
        for (action, kc) in [
            (
                KeyAction::Combo {
                    mods: mods::RALT,
                    code: 0x04,
                },
                0x1404,
            ),
            (KeyAction::Macro(3), 0x7703),
            (KeyAction::Transparent, 0x0001),
        ] {
            d.apply(&Change::KeyMap {
                layer: 6,
                key: del,
                action,
            })
            .unwrap();
            assert_eq!(kb.lock().unwrap().key(6, 2, 14), kc);
            assert_eq!(kb_state(&d).0.keymap[6][del], action);
        }
    }

    #[test]
    fn a_lighting_change_lands_on_the_board_and_is_saved() {
        let (d, kb) = open_with(|_| {});
        let (_, mut l) = kb_state(&d);
        l.effect = 30;
        l.speed = 200;
        l.brightness = 128;
        l.color = Rgb::new(0, 255, 0);
        d.apply(&Change::Lighting {
            area: AREA,
            state: l.clone(),
        })
        .unwrap();
        {
            let b = kb.lock().unwrap();
            let rgb = b.rgb.unwrap();
            assert!(rgb.enabled);
            assert_eq!((rgb.mode, rgb.speed, rgb.hue, rgb.sat), (30, 200, 85, 255));
            assert_eq!(b.saved_rgb, b.rgb, "custom_save で保存される");
        }
        let (_, back) = kb_state(&d);
        assert_eq!((back.effect, back.speed), (30, 200));
        assert_eq!(back.color, hs_to_rgb(85, 255));
        // 明度は本体の最大輝度 (196) に縮めて持つので ±1 の丸めが出る。
        assert!(back.brightness.abs_diff(128) <= 1, "{}", back.brightness);
        // 読み戻した状態をそのまま送っても何も書かない (色がずれていかない)。
        kb.lock().unwrap().log.clear();
        d.apply(&Change::Lighting {
            area: AREA,
            state: back,
        })
        .unwrap();
        let sent = sent_commands(&kb);
        assert!(sent.iter().all(|&c| c == 0x08), "{sent:?}");
    }

    #[test]
    fn the_light_switch_is_effect_zero() {
        let (d, kb) = open_with(|b| b.rgb.as_mut().unwrap().mode = 12);
        let (_, mut l) = kb_state(&d);
        l.on = false;
        d.apply(&Change::Lighting {
            area: AREA,
            state: l.clone(),
        })
        .unwrap();
        assert!(!kb.lock().unwrap().rgb.unwrap().enabled);
        // 消灯中も直前のエフェクトを返す (点灯に戻すと元の見た目)。
        let (_, off) = kb_state(&d);
        assert!(!off.on);
        assert_eq!(off.effect, 12);
        let mut on = off.clone();
        on.on = true;
        d.apply(&Change::Lighting {
            area: AREA,
            state: on,
        })
        .unwrap();
        let rgb = kb.lock().unwrap().rgb.unwrap();
        assert!(rgb.enabled && rgb.mode == 12);
    }

    fn key_event(usage: u16, edge: MacroEdge, delay_ms: u32) -> MacroEvent {
        MacroEvent {
            input: MacroInput::Key(usage),
            edge,
            delay_ms,
        }
    }

    #[test]
    fn a_macro_change_lands_on_the_board_and_keeps_the_other_slots() {
        let (d, kb) = open_with(|_| {});
        let def = MacroDef {
            name: "マクロ 3".into(),
            events: vec![
                key_event(0xE0, MacroEdge::Down, 0),
                key_event(0x06, MacroEdge::Down, 0),
                key_event(0x06, MacroEdge::Up, 30),
                key_event(0xE0, MacroEdge::Up, 0),
            ],
            mode: 0,
            repeat: 1,
        };
        d.apply(&Change::Macro {
            slot: 2,
            def: Some(def.clone()),
        })
        .unwrap();
        {
            let b = kb.lock().unwrap();
            let slots = macros::split(&b.macros, 16);
            assert_eq!(slots[0], b"hi", "他のスロットはそのまま");
            assert_eq!(slots[2], macros::encode(&def.events).unwrap());
            assert_eq!(*b.macros.last().unwrap(), 0, "書き終わりは最終バイト 0");
            // 書き込みの前後を最終バイト (offset 511) の 0xFF / 0x00 で囲み、
            // 間には変わった 28 B (先頭の 1 塊) だけを書く。
            let writes: Vec<&[u8]> = b
                .log
                .iter()
                .filter(|r| r[0] == 0x0F)
                .map(|r| &r[..5])
                .collect();
            assert_eq!(writes.len(), 3);
            assert_eq!(writes[0], &[0x0F, 0x01, 0xFF, 1, 0xFF]);
            assert_eq!(&writes[1][..4], &[0x0F, 0x00, 0x00, 28]);
            assert_eq!(writes[2], &[0x0F, 0x01, 0xFF, 1, 0x00]);
        }
        let (k, _) = kb_state(&d);
        assert_eq!(k.macros[2].as_ref().unwrap().events, def.events);
        // 削除 (None) でスロット 0 を空に — 後ろのスロットの中身はそのまま。
        d.apply(&Change::Macro { slot: 0, def: None }).unwrap();
        let (k, _) = kb_state(&d);
        assert!(k.macros[0].is_none());
        assert_eq!(k.macros[2].as_ref().unwrap().events, def.events);
    }

    #[test]
    fn writes_outside_the_board_are_rejected_without_sending() {
        let (d, kb) = open_with(|_| {});
        let esc = key_at(&d, 0, 0);
        let bad = [
            Change::KeyMap {
                layer: 8,
                key: esc,
                action: KeyAction::None,
            },
            Change::KeyMap {
                layer: 0,
                key: 64,
                action: KeyAction::None,
            },
            Change::KeyMap {
                layer: 0,
                key: esc,
                action: KeyAction::Macro(16),
            },
            Change::KeyMap {
                layer: 0,
                key: esc,
                action: KeyAction::Combo {
                    mods: mods::LCTRL | mods::RCTRL,
                    code: 0x04,
                },
            },
            Change::Macro {
                slot: 16,
                def: None,
            },
            Change::KeyMapReset { layer: 0 },
            Change::Profile(1),
        ];
        for c in &bad {
            assert!(d.apply(c).is_err(), "{c:?}");
        }
        let sent = sent_commands(&kb);
        assert!(sent.iter().all(|&c| c != 0x05 && c != 0x0F), "{sent:?}");
    }

    #[test]
    fn an_unknown_protocol_is_read_only() {
        let (d, kb) = open_with(|b| b.protocol = 11);
        assert_eq!(d.info().firmware.as_deref(), Some("VIA 11"));
        let c = d.caps();
        let k = c.keyboard.as_ref().unwrap();
        assert!(c.lighting.is_empty() && k.macros.is_none() && !k.combos);
        assert_eq!(k.catalog.len(), 2);
        // 読み取りはできる (版によらない範囲だけ解釈)。
        let s = d.read().unwrap();
        assert!(s.lighting.is_empty());
        assert_eq!(
            s.keyboard.unwrap().keymap[0][key_at(&d, 0, 0)],
            KeyAction::Code(0x04)
        );
        let before = kb.lock().unwrap().keymap.clone();
        let err = d
            .apply(&Change::KeyMap {
                layer: 7,
                key: 0,
                action: KeyAction::Code(0x68),
            })
            .unwrap_err();
        assert!(matches!(err, HubError::NotImplemented(_)), "{err}");
        assert_eq!(kb.lock().unwrap().keymap, before);
        assert!(!sent_commands(&kb).contains(&0x05));
    }

    #[test]
    fn protocol_13_uses_the_rgb_matrix_keycodes() {
        let (d, _) = open_with(|b| {
            b.protocol = 13;
            b.keycodes_version = Some(0x0000_0009);
        });
        let k = d.caps().keyboard.unwrap();
        assert_eq!(k.code_label(0x7849).map(|l| l.0), Some("明るさ +"));
        assert_eq!(k.code_label(0x7827), None);
        // キーコード版が読めない 13 は書き込み不可 (VIA と同じ扱い)。
        let (d, _) = open_with(|b| b.protocol = 13);
        assert!(!d.caps().keyboard.unwrap().combos);
    }

    #[test]
    fn colors_survive_the_hue_saturation_round_trip() {
        for h in 0..=255u8 {
            assert_eq!(rgb_to_hs(hs_to_rgb(h, 255)), (h, 255), "h={h}");
        }
        assert_eq!(hs_to_rgb(0, 255), Rgb::new(255, 0, 0));
        assert_eq!(hs_to_rgb(0, 0), Rgb::new(255, 255, 255));
        assert_eq!(rgb_to_hs(Rgb::new(0, 255, 0)), (85, 255));
        assert_eq!(rgb_to_hs(Rgb::new(0, 0, 255)), (171, 255));
        assert_eq!(rgb_to_hs(Rgb::new(40, 40, 40)), (0, 0));
    }
}
