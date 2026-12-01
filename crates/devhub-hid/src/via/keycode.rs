//! VIA のキーコード (QMK の 16 bit キーコード) と `KeyAction` の相互変換、
//! および割り当て候補 (catalog) の組み立て。純粋関数だけで、HID は触らない。
//!
//! 番号は QMK のキーコード仕様 (`data/constants/keycodes/keycodes_0.0.x*.hjson`) と
//! VIA の docs (caniusevia.com: protocol 12 までは旧 `RGB_*`、13 は `RM_*`) から自前で整理した
//! もの (docs/PROTOCOL_NOTES.md §8)。catalog のコードは QMK キーコードをそのまま u32 にする。

use devhub_core::backend::{HubError, HubResult};
use devhub_core::keys::HID_KEYS;
use devhub_core::model::{KeyAction, KeyChoice, KeyGroup};
use std::ops::RangeInclusive;

/// キーコード辞書。VIA プロトコル版 (と 13 ではキーコード版) で決まる。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dict {
    /// プロトコル 12: QMK 0.19 以降の番号。RGB Matrix のキーは旧 `RGB_*` (0x7820–)。
    V12,
    /// プロトコル 13: 同じ番号で、RGB Matrix のキーは `RM_*` (0x7840–)。
    V13,
    /// 未実装の版 (値はプロトコル版)。基本キーと修飾つきキーだけ読み、書き込みは拒否する。
    Unknown(u16),
}

impl Dict {
    /// `protocol` = コマンド 0x01 の応答。`keycodes` = キーボード値 0x06
    /// (QMK のキーコード版、BCD `0x00MMmmpp`)。VIA と同じく、13 はキーコード版が
    /// 読めて `RM_*` を持つ版 (0.0.4 以降) のときだけ 13 の辞書を使う。
    pub fn detect(protocol: u16, keycodes: Option<u32>) -> Self {
        match (protocol, keycodes) {
            (12, _) => Dict::V12,
            (13, Some(v)) if v >> 16 == 0 && (v & 0xFFFF) >= 0x0004 => Dict::V13,
            (p, _) => Dict::Unknown(p),
        }
    }

    /// 書き込みを実装済みの版か。
    pub fn writable(self) -> bool {
        !matches!(self, Dict::Unknown(_))
    }
}

// QMK のキーコード範囲 (keycodes_0.0.1.hjson の ranges。0.0.9 まで同じ値)。
const KC_NO: u16 = 0x0000;
const KC_TRANSPARENT: u16 = 0x0001;
/// 修飾 + 基本キー: bit 8–11 = Ctrl/Shift/Alt/GUI、bit 12 = 右手、下位 8 bit = 基本キー。
const QK_MODS: RangeInclusive<u16> = 0x0100..=0x1FFF;
const QK_TO: u16 = 0x5200;
const QK_MOMENTARY: u16 = 0x5220;
const QK_TOGGLE_LAYER: u16 = 0x5260;
const QK_ONE_SHOT_LAYER: u16 = 0x5280;
const QK_LAYER_TAP_TOGGLE: u16 = 0x52C0;
/// レイヤー系キーが表せる層の数 (各範囲は 0x1F 幅)。
pub const MAX_LAYERS: u8 = 32;
/// `QK_MACRO_0`。動的マクロ n は 0x7700 + n。
const QK_MACRO: u16 = 0x7700;
/// `QK_MACRO_0..=QK_MACRO_31`。
pub const MAX_MACROS: u8 = 32;
/// `QK_KB_0`。VIA 定義の `customKeycodes[i]` は 0x7E00 + i。
pub const QK_KB: u16 = 0x7E00;
/// QMK の 5 bit 修飾フィールドの右手フラグ。
const MOD_RIGHT: u8 = 0x10;

/// QMK キーコード → `KeyAction`。
///
/// - 0x0000 → `None`、0x0001 → `Transparent`
/// - 修飾 + 基本キー (0x0100–0x1FFF) → `Combo { mods: HID の修飾バイト, code: 基本キー }`
///   (修飾ビットが 0 の 0x1000|kc だけは `Code` のまま — 戻すと別の値になるため)
/// - 動的マクロ (0x7700–0x771F) → `Macro(n)` (実装済みの辞書だけ)
/// - それ以外 → `Code(生の値)`
pub fn decode(kc: u16, dict: Dict) -> KeyAction {
    match kc {
        KC_NO => KeyAction::None,
        KC_TRANSPARENT => KeyAction::Transparent,
        c if QK_MODS.contains(&c) => match hid_mods(((c >> 8) & 0x1F) as u8) {
            Some(mods) => KeyAction::Combo {
                mods,
                code: (c & 0xFF) as u32,
            },
            None => KeyAction::Code(c as u32),
        },
        c if dict.writable() && (QK_MACRO..QK_MACRO + MAX_MACROS as u16).contains(&c) => {
            KeyAction::Macro((c - QK_MACRO) as u8)
        }
        c => KeyAction::Code(c as u32),
    }
}

/// `KeyAction` → QMK キーコード。未実装の版には書かない。
pub fn encode(a: &KeyAction, dict: Dict) -> HubResult<u16> {
    if !dict.writable() {
        return Err(HubError::NotImplemented(
            "この VIA プロトコル版での書き込み",
        ));
    }
    Ok(match *a {
        KeyAction::None => KC_NO,
        KeyAction::Transparent => KC_TRANSPARENT,
        KeyAction::Code(c) => u16::try_from(c)
            .map_err(|_| HubError::Invalid(format!("キーコード 0x{c:X} は 16 bit を超えます")))?,
        KeyAction::Combo { mods, code } => {
            let base = u8::try_from(code).map_err(|_| {
                HubError::Invalid(format!(
                    "組み合わせにできるのは基本キー (0x00–0xFF) だけです: 0x{code:X}"
                ))
            })?;
            if mods == 0 {
                base as u16
            } else {
                ((qmk_mods(mods)? as u16) << 8) | base as u16
            }
        }
        KeyAction::Macro(n) if n < MAX_MACROS => QK_MACRO + n as u16,
        KeyAction::Macro(n) => {
            return Err(HubError::Invalid(format!(
                "マクロ {} は QMK のマクロキー (32 個) の範囲外です",
                n as u16 + 1
            )))
        }
    })
}

/// QMK の 5 bit 修飾フィールド → HID の修飾バイト (`model::mods`)。修飾が無ければ None。
fn hid_mods(field: u8) -> Option<u8> {
    let m = field & 0x0F;
    match (m, field & MOD_RIGHT != 0) {
        (0, _) => None,
        (m, true) => Some(m << 4),
        (m, false) => Some(m),
    }
}

/// HID の修飾バイト → QMK の 5 bit 修飾フィールド。QMK は左右を混ぜられない。
fn qmk_mods(mods: u8) -> HubResult<u8> {
    match (mods & 0x0F, mods >> 4) {
        (left, 0) => Ok(left),
        (0, right) => Ok(MOD_RIGHT | right),
        _ => Err(HubError::Invalid(
            "左右の修飾キーを混ぜた組み合わせは VIA では表せません".into(),
        )),
    }
}

// ------------------------------------------------------------------ 割り当て候補

/// 機種固有のキー (VIA 定義の `customKeycodes`)。`index` は配列位置 = `QK_KB + index`。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CustomKey {
    pub index: u8,
    pub label: &'static str,
    pub short: &'static str,
}

/// catalog の材料 (機種表と本体から読んだ値)。
pub struct CatalogSpec<'a> {
    pub dict: Dict,
    pub layers: u8,
    /// RGB Matrix を持つ (照明キーのグループを出す)。
    pub rgb_matrix: bool,
    /// 機種固有キーのグループ名と中身。
    pub custom: Option<(&'static str, &'a [CustomKey])>,
}

fn group(name: &str, keys: impl IntoIterator<Item = (u32, String, String)>) -> KeyGroup {
    KeyGroup {
        name: name.into(),
        keys: keys
            .into_iter()
            .map(|(code, label, short)| KeyChoice {
                code,
                label,
                short: Some(short),
            })
            .collect(),
    }
}

fn fixed(v: &[(u16, &str, &str)]) -> Vec<(u32, String, String)> {
    v.iter()
        .map(|&(c, l, s)| (c as u32, l.into(), s.into()))
        .collect()
}

/// メディア・システム (QMK 基本キー 0xA5–0xC2。0xC1/0xC2 は keycodes 0.0.2 から)。
const MEDIA: &[(u16, &str, &str)] = &[
    (0xAE, "再生/一時停止", "⏯"),
    (0xAD, "停止", "⏹"),
    (0xAB, "次の曲", "⏭"),
    (0xAC, "前の曲", "⏮"),
    (0xBB, "早送り", "⏩"),
    (0xBC, "巻き戻し", "⏪"),
    (0xA9, "音量 +", "🔊"),
    (0xAA, "音量 −", "🔉"),
    (0xA8, "ミュート", "🔇"),
    (0xBD, "画面の明るさ +", "☀+"),
    (0xBE, "画面の明るさ −", "☀−"),
    (0xC1, "Mission Control", "MCtl"),
    (0xC2, "Launchpad", "LPad"),
    (0xB2, "電卓", "Calc"),
    (0xB3, "マイコンピュータ", "PC"),
    (0xB1, "メール", "Mail"),
    (0xB4, "Web 検索", "Srch"),
    (0xB5, "Web ホーム", "Home"),
    (0xB6, "Web 戻る", "Back"),
    (0xB7, "Web 進む", "Fwd"),
    (0xB9, "更新", "Ref"),
    (0xBF, "コントロールパネル", "CPnl"),
    (0xC0, "アシスタント", "Asst"),
    (0xB0, "取り出し", "Ejct"),
    (0xA6, "システムスリープ", "Slp"),
    (0xA7, "システムウェイク", "Wake"),
    (0xA5, "電源", "Pwr"),
];

/// マウスキー (QMK 基本キー 0xCD–0xDF)。
const MOUSE: &[(u16, &str, &str)] = &[
    (0xD1, "マウス左", "M左"),
    (0xD2, "マウス右", "M右"),
    (0xD3, "マウス中", "M中"),
    (0xD4, "マウス 4 (戻る)", "M4"),
    (0xD5, "マウス 5 (進む)", "M5"),
    (0xCD, "カーソル上", "M↑"),
    (0xCE, "カーソル下", "M↓"),
    (0xCF, "カーソル左", "M←"),
    (0xD0, "カーソル右", "M→"),
    (0xD9, "ホイール上", "W↑"),
    (0xDA, "ホイール下", "W↓"),
    (0xDB, "ホイール左", "W←"),
    (0xDC, "ホイール右", "W→"),
    (0xDD, "マウス加速 0", "Acl0"),
    (0xDE, "マウス加速 1", "Acl1"),
    (0xDF, "マウス加速 2", "Acl2"),
];

/// プロトコル 12 の RGB キー (旧 `RGB_*`。RGB Matrix もこの範囲で操作する)。
const RGB_LEGACY: &[(u16, &str, &str)] = &[
    (0x7820, "ライト ON/OFF", "RGB⏻"),
    (0x7821, "次のエフェクト", "RGB▶"),
    (0x7822, "前のエフェクト", "RGB◀"),
    (0x7823, "色相 +", "Hue+"),
    (0x7824, "色相 −", "Hue−"),
    (0x7825, "彩度 +", "Sat+"),
    (0x7826, "彩度 −", "Sat−"),
    (0x7827, "明るさ +", "Bri+"),
    (0x7828, "明るさ −", "Bri−"),
    (0x7829, "速度 +", "Spd+"),
    (0x782A, "速度 −", "Spd−"),
];

/// プロトコル 13 の RGB Matrix キー (`RM_*`、keycodes 0.0.4 以降)。
const RGB_MATRIX: &[(u16, &str, &str)] = &[
    (0x7842, "ライト ON/OFF", "RGB⏻"),
    (0x7840, "ライト ON", "RGB on"),
    (0x7841, "ライト OFF", "RGB off"),
    (0x7843, "次のエフェクト", "RGB▶"),
    (0x7844, "前のエフェクト", "RGB◀"),
    (0x7845, "色相 +", "Hue+"),
    (0x7846, "色相 −", "Hue−"),
    (0x7847, "彩度 +", "Sat+"),
    (0x7848, "彩度 −", "Sat−"),
    (0x7849, "明るさ +", "Bri+"),
    (0x784A, "明るさ −", "Bri−"),
    (0x784B, "速度 +", "Spd+"),
    (0x784C, "速度 −", "Spd−"),
];

/// 割り当て候補。先頭は必ず「基本キー」(UI は組み合わせキーの候補に先頭グループを使う)。
pub fn catalog(spec: &CatalogSpec) -> Vec<KeyGroup> {
    let is_mod = |u: u16| (0xE0..=0xE7).contains(&u);
    let basic = HID_KEYS
        .iter()
        .filter(|k| !is_mod(k.0))
        .map(|&(u, l, s)| (u as u32, l.into(), s.into()));
    let mods = HID_KEYS
        .iter()
        .filter(|k| is_mod(k.0))
        .map(|&(u, l, s)| (u as u32, l.into(), s.into()));
    let mut out = vec![group("基本キー", basic), group("修飾キー", mods)];
    let rgb = match spec.dict {
        // 未実装の版は番号が違いうるので、版によらない基本キーだけ出す。
        Dict::Unknown(_) => return out,
        Dict::V12 => RGB_LEGACY,
        Dict::V13 => RGB_MATRIX,
    };
    out.push(group("メディア", fixed(MEDIA)));
    out.push(group("マウス", fixed(MOUSE)));
    let layers = spec.layers.min(MAX_LAYERS);
    let layer_keys = [
        (QK_MOMENTARY, "MO", "を押している間"),
        (QK_TOGGLE_LAYER, "TG", "をオン/オフ"),
        (QK_TO, "TO", "へ切り替え"),
        (
            QK_LAYER_TAP_TOGGLE,
            "TT",
            "を押している間 (5 回タップで固定)",
        ),
        (QK_ONE_SHOT_LAYER, "OSL", "を次の 1 キーだけ"),
    ];
    out.push(group(
        "レイヤー",
        layer_keys.iter().flat_map(|&(base, name, what)| {
            (0..layers).map(move |n| {
                (
                    (base + n as u16) as u32,
                    format!("L{n} {what} ({name})"),
                    format!("{name}{n}"),
                )
            })
        }),
    ));
    if spec.rgb_matrix {
        out.push(group("ライティング", fixed(rgb)));
    }
    if let Some((name, keys)) = spec.custom {
        out.push(group(
            name,
            keys.iter().map(|k| {
                (
                    (QK_KB + k.index as u16) as u32,
                    k.label.into(),
                    k.short.into(),
                )
            }),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use devhub_core::model::mods;

    const DICTS: [Dict; 2] = [Dict::V12, Dict::V13];

    #[test]
    fn detect_picks_the_dictionary_from_the_protocol() {
        assert_eq!(Dict::detect(12, None), Dict::V12);
        assert_eq!(Dict::detect(12, Some(0x0000_0003)), Dict::V12);
        // 13 はキーコード版が読めて RM_* を持つ (0.0.4 以降) ときだけ。
        assert_eq!(Dict::detect(13, Some(0x0000_0009)), Dict::V13);
        assert_eq!(Dict::detect(13, Some(0x0000_0004)), Dict::V13);
        assert_eq!(Dict::detect(13, None), Dict::Unknown(13));
        assert_eq!(Dict::detect(13, Some(0x0000_0003)), Dict::Unknown(13));
        assert_eq!(Dict::detect(13, Some(0x0001_0000)), Dict::Unknown(13));
        // 番号の違う旧版 (MO が 0x5100 だった頃) と未知の新版。
        assert_eq!(Dict::detect(9, None), Dict::Unknown(9));
        assert_eq!(Dict::detect(11, None), Dict::Unknown(11));
        assert_eq!(Dict::detect(14, Some(9)), Dict::Unknown(14));
        assert!(Dict::V12.writable() && Dict::V13.writable());
        assert!(!Dict::Unknown(11).writable());
    }

    #[test]
    fn every_key_action_maps_in_both_directions() {
        // (キーコード, KeyAction) — 往復とも一致すること。
        let cases = [
            (0x0000, KeyAction::None),
            (0x0001, KeyAction::Transparent),
            (0x0004, KeyAction::Code(0x04)),   // KC_A
            (0x00E1, KeyAction::Code(0xE1)),   // KC_LSFT
            (0x00A9, KeyAction::Code(0xA9)),   // KC_VOLU
            (0x5221, KeyAction::Code(0x5221)), // MO(1)
            (0x7827, KeyAction::Code(0x7827)), // RGB_VAI (旧)
            (0x7E13, KeyAction::Code(0x7E13)), // QK_KB_19 (NuPhy DEV_RESET)
            (0x2204, KeyAction::Code(0x2204)), // 修飾タップ (表示はコードのまま)
            (0x4129, KeyAction::Code(0x4129)), // LT(1, KC_ESC)
            (0x1004, KeyAction::Code(0x1004)), // 右手フラグだけ (修飾なし)
            (
                0x0104, // LCTL(KC_A)
                KeyAction::Combo {
                    mods: mods::LCTRL,
                    code: 0x04,
                },
            ),
            (
                0x0A1E, // LSFT(LGUI(KC_1))
                KeyAction::Combo {
                    mods: mods::LSHIFT | mods::LGUI,
                    code: 0x1E,
                },
            ),
            (
                0x1F29, // 右手 Ctrl+Shift+Alt+GUI + Esc
                KeyAction::Combo {
                    mods: mods::RCTRL | mods::RSHIFT | mods::RALT | mods::RGUI,
                    code: 0x29,
                },
            ),
            (
                0x1404, // RALT(KC_A)
                KeyAction::Combo {
                    mods: mods::RALT,
                    code: 0x04,
                },
            ),
            (0x7700, KeyAction::Macro(0)),
            (0x770F, KeyAction::Macro(15)),
            (0x771F, KeyAction::Macro(31)),
            (0x7720, KeyAction::Code(0x7720)), // QK_MACRO の外
        ];
        for dict in DICTS {
            for (kc, a) in &cases {
                assert_eq!(decode(*kc, dict), *a, "decode {kc:#06x} {dict:?}");
                assert_eq!(encode(a, dict).unwrap(), *kc, "encode {a:?} {dict:?}");
            }
        }
    }

    #[test]
    fn every_keycode_round_trips() {
        for dict in DICTS {
            for kc in 0..=u16::MAX {
                assert_eq!(encode(&decode(kc, dict), dict).unwrap(), kc, "{kc:#06x}");
            }
        }
    }

    #[test]
    fn encode_rejects_what_qmk_cannot_hold() {
        let d = Dict::V12;
        // 左右の修飾の混在。
        let mixed = KeyAction::Combo {
            mods: mods::LCTRL | mods::RSHIFT,
            code: 0x04,
        };
        assert!(matches!(encode(&mixed, d), Err(HubError::Invalid(_))));
        // 基本キー以外との組み合わせ。
        let wide = KeyAction::Combo {
            mods: mods::LCTRL,
            code: 0x5221,
        };
        assert!(matches!(encode(&wide, d), Err(HubError::Invalid(_))));
        assert!(matches!(
            encode(&KeyAction::Code(0x1_0000), d),
            Err(HubError::Invalid(_))
        ));
        assert!(matches!(
            encode(&KeyAction::Macro(32), d),
            Err(HubError::Invalid(_))
        ));
        // 修飾なしの組み合わせは基本キーそのもの。
        let plain = KeyAction::Combo {
            mods: 0,
            code: 0x04,
        };
        assert_eq!(encode(&plain, d).unwrap(), 0x0004);
    }

    #[test]
    fn unknown_protocol_reads_the_stable_ranges_and_refuses_writes() {
        let d = Dict::Unknown(11);
        assert_eq!(decode(0x0000, d), KeyAction::None);
        assert_eq!(decode(0x0001, d), KeyAction::Transparent);
        assert_eq!(decode(0x0004, d), KeyAction::Code(0x04));
        assert_eq!(
            decode(0x0104, d),
            KeyAction::Combo {
                mods: mods::LCTRL,
                code: 0x04
            }
        );
        // 旧版ではマクロの番号が違うので生のまま。
        assert_eq!(decode(0x7700, d), KeyAction::Code(0x7700));
        for a in [KeyAction::None, KeyAction::Code(0x04), KeyAction::Macro(0)] {
            assert!(matches!(encode(&a, d), Err(HubError::NotImplemented(_))));
        }
    }

    fn codes(groups: &[KeyGroup], name: &str) -> Vec<u32> {
        groups
            .iter()
            .find(|g| g.name == name)
            .map(|g| g.keys.iter().map(|k| k.code).collect())
            .unwrap_or_default()
    }

    const NUPHY: &[CustomKey] = &[
        CustomKey {
            index: 1,
            label: "USB 接続に切り替え",
            short: "USB",
        },
        CustomKey {
            index: 19,
            label: "工場出荷時に戻す",
            short: "Reset",
        },
    ];

    #[test]
    fn catalog_follows_the_protocol_and_the_layer_count() {
        let spec = |dict| CatalogSpec {
            dict,
            layers: 8,
            rgb_matrix: true,
            custom: Some(("NuPhy", NUPHY)),
        };
        let v12 = catalog(&spec(Dict::V12));
        let names: Vec<&str> = v12.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "基本キー",
                "修飾キー",
                "メディア",
                "マウス",
                "レイヤー",
                "ライティング",
                "NuPhy"
            ]
        );
        // 先頭 (組み合わせ候補) は 8 bit の基本キーだけ・修飾は別グループ。
        assert!(codes(&v12, "基本キー").iter().all(|&c| c <= 0xA4));
        assert_eq!(codes(&v12, "修飾キー"), (0xE0..=0xE7).collect::<Vec<u32>>());
        // レイヤー: 層ごとに MO/TG/TO/TT/OSL。
        let layer = codes(&v12, "レイヤー");
        assert_eq!(layer.len(), 8 * 5);
        for c in [0x5220, 0x5227, 0x5261, 0x5203, 0x52C4, 0x5287] {
            assert!(layer.contains(&c), "{c:#06x}");
        }
        assert!(!layer.contains(&0x5228), "8 層を超える MO(8) は出さない");
        // 照明: 12 は旧 RGB_*、13 は RM_*。
        assert!(codes(&v12, "ライティング").contains(&0x7827));
        let v13 = catalog(&spec(Dict::V13));
        let rm = codes(&v13, "ライティング");
        assert!(rm.contains(&0x7849) && !rm.contains(&0x7827));
        // 機種固有キーは QK_KB + 配列位置。
        assert_eq!(codes(&v12, "NuPhy"), [0x7E01, 0x7E13]);
        // コードはグループをまたいで一意 (表示名の引き当てが曖昧にならない)。
        let mut all: Vec<u32> = v12
            .iter()
            .flat_map(|g| g.keys.iter().map(|k| k.code))
            .collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
        // 候補はすべて書き込める (decode が Code に戻す) こと。
        for c in v12.iter().flat_map(|g| g.keys.iter()) {
            let kc = c.code as u16;
            assert_eq!(
                decode(kc, Dict::V12),
                KeyAction::Code(c.code),
                "{}",
                c.label
            );
        }
    }

    #[test]
    fn unknown_protocol_offers_basic_keys_only() {
        let groups = catalog(&CatalogSpec {
            dict: Dict::Unknown(11),
            layers: 4,
            rgb_matrix: true,
            custom: Some(("NuPhy", NUPHY)),
        });
        let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["基本キー", "修飾キー"]);
    }
}
