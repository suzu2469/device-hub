//! VIA 機種表。機種ごとの違い (配列・層の名前・照明・独自キー) はここに 1 行足すだけ。
//! `model` は registry の `KnownDevice::model` と同じ文字列で引く。
//!
//! Air60 V2 の値の出どころ (docs/PROTOCOL_NOTES.md §8.6):
//! - 配列・マトリクス (6×17)・エフェクト名・独自キー … NuPhy 公式の VIA 定義
//!   `nuphy-air60-v2-via.json` (nuphy.com「JSON files for NuPhy keyboards」、2023-11-29)
//! - 層の数 (8) と既定の層の役割 … NuPhy の QMK ソース (nuphy-src/qmk_firmware、
//!   `keyboards/nuphy/air60_v2/ansi`) の `dynamic_keymap.layer_count` と既定キーマップの注釈

use super::keycode::CustomKey;
use devhub_core::model::LayoutKey;

/// 物理キー 1 個 (VIA 定義の KLE と同じ並び)。
#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub row: u8,
    pub col: u8,
    /// 幅 (1u 単位)。
    pub w: f32,
    pub label: &'static str,
}

/// 機種 1 行。
#[derive(Debug)]
pub struct ViaModel {
    pub model: &'static str,
    /// スイッチマトリクス (VIA 定義の `matrix`)。キーマップバッファはこの大きさで並ぶ。
    pub rows: u8,
    pub cols: u8,
    /// KLE の行。y = 行番号、x は行内で幅を積み上げる (この機種は段ずらしが無い)。
    pub kle: &'static [&'static [Key]],
    /// 層数 (コマンド 0x11) が読めなかったときの値。
    pub layers_fallback: u8,
    /// 既定キーマップでの層の役割 (UI の層名に添える)。
    pub layer_roles: &'static [&'static str],
    /// RGB Matrix のエフェクト名。index = VIA の effect 値 (0 = 消灯)。None = 照明なし。
    pub effects: Option<&'static [&'static str]>,
    /// 独自キー (`customKeycodes`) のグループ名と中身。
    pub custom: Option<(&'static str, &'static [CustomKey])>,
}

impl ViaModel {
    /// 表示用の配列。`LayoutKey::id` = `(row << 8) | col`。
    pub fn layout(&self) -> Vec<LayoutKey> {
        let mut out = Vec::new();
        for (y, row) in self.kle.iter().enumerate() {
            let mut x = 0.0;
            for k in row.iter() {
                out.push(LayoutKey {
                    id: ((k.row as u16) << 8) | k.col as u16,
                    x,
                    y: y as f32,
                    w: k.w,
                    h: 1.0,
                    label: k.label.into(),
                });
                x += k.w;
            }
        }
        out
    }

    /// 層 `i` の表示名。
    pub fn layer_name(&self, i: u8) -> String {
        match self.layer_roles.get(i as usize) {
            Some(role) => format!("L{i} {role}"),
            None => format!("L{i}"),
        }
    }
}

/// `LayoutKey::id` → (row, col)。
pub fn matrix_pos(id: u16) -> (u8, u8) {
    ((id >> 8) as u8, (id & 0xFF) as u8)
}

/// registry の model から機種行を引く。
pub fn find(model: &str) -> Option<&'static ViaModel> {
    MODELS.iter().find(|m| m.model == model)
}

pub const MODELS: &[ViaModel] = &[AIR60_V2];

const fn k(row: u8, col: u8, w: f32, label: &'static str) -> Key {
    Key { row, col, w, label }
}

const AIR60_V2: ViaModel = ViaModel {
    model: "nuphy-air60-v2",
    rows: 6,
    cols: 17,
    kle: &[
        &[
            k(0, 0, 1.0, "Esc"),
            k(1, 1, 1.0, "1"),
            k(1, 2, 1.0, "2"),
            k(1, 3, 1.0, "3"),
            k(1, 4, 1.0, "4"),
            k(1, 5, 1.0, "5"),
            k(1, 6, 1.0, "6"),
            k(1, 7, 1.0, "7"),
            k(1, 8, 1.0, "8"),
            k(1, 9, 1.0, "9"),
            k(1, 10, 1.0, "0"),
            k(1, 11, 1.0, "-"),
            k(1, 12, 1.0, "="),
            k(1, 13, 2.0, "Backspace"),
        ],
        &[
            k(2, 0, 1.5, "Tab"),
            k(2, 1, 1.0, "Q"),
            k(2, 2, 1.0, "W"),
            k(2, 3, 1.0, "E"),
            k(2, 4, 1.0, "R"),
            k(2, 5, 1.0, "T"),
            k(2, 6, 1.0, "Y"),
            k(2, 7, 1.0, "U"),
            k(2, 8, 1.0, "I"),
            k(2, 9, 1.0, "O"),
            k(2, 10, 1.0, "P"),
            k(2, 11, 1.0, "["),
            k(2, 12, 1.0, "]"),
            k(2, 13, 1.5, "\\"),
        ],
        &[
            k(3, 0, 1.75, "Caps"),
            k(3, 1, 1.0, "A"),
            k(3, 2, 1.0, "S"),
            k(3, 3, 1.0, "D"),
            k(3, 4, 1.0, "F"),
            k(3, 5, 1.0, "G"),
            k(3, 6, 1.0, "H"),
            k(3, 7, 1.0, "J"),
            k(3, 8, 1.0, "K"),
            k(3, 9, 1.0, "L"),
            k(3, 10, 1.0, ";"),
            k(3, 11, 1.0, "'"),
            k(3, 13, 2.25, "Enter"),
        ],
        &[
            k(4, 0, 2.0, "Shift"),
            k(4, 2, 1.0, "Z"),
            k(4, 3, 1.0, "X"),
            k(4, 4, 1.0, "C"),
            k(4, 5, 1.0, "V"),
            k(4, 6, 1.0, "B"),
            k(4, 7, 1.0, "N"),
            k(4, 8, 1.0, "M"),
            k(4, 9, 1.0, ","),
            k(4, 10, 1.0, "."),
            k(4, 11, 1.0, "/"),
            k(4, 13, 1.0, "Shift"),
            k(4, 15, 1.0, "↑"),
            // 右端の Del はマトリクス上 2 行目の 14 列。
            k(2, 14, 1.0, "Del"),
        ],
        &[
            k(5, 0, 1.25, "Ctrl"),
            k(5, 1, 1.25, "Opt"),
            k(5, 2, 1.25, "Cmd"),
            k(5, 6, 6.25, "Space"),
            k(5, 9, 1.0, "Cmd"),
            k(5, 10, 1.0, "Fn"),
            k(5, 14, 1.0, "←"),
            k(5, 15, 1.0, "↓"),
            k(5, 16, 1.0, "→"),
        ],
    ],
    layers_fallback: 8,
    // 既定キーマップ: Mac/Win は本体のスイッチで基本層 (0 / 3) が切り替わる。
    layer_roles: &[
        "Mac",
        "Mac Fn",
        "Mac Fn+Shift",
        "Win",
        "Win Fn",
        "Win Fn+Shift",
        "サイドライト",
    ],
    effects: Some(&[
        "消灯",
        "単色",
        "グラデーション (上下)",
        "グラデーション (左右)",
        "呼吸",
        "バンド (彩度)",
        "バンド (明度)",
        "風車 (彩度)",
        "風車 (明度)",
        "渦巻き (彩度)",
        "渦巻き (明度)",
        "全体で色を循環",
        "色の循環 (左右)",
        "色の循環 (上下)",
        "虹の山形",
        "色の循環 (外→内)",
        "色の循環 (外→内・2 点)",
        "色の循環 (風車)",
        "色の循環 (渦巻き)",
        "ビーコン (2 色)",
        "虹のビーコン",
        "虹の風車",
        "雨粒",
        "ジェリービーンの雨粒",
        "色相の呼吸",
        "色相の振り子",
        "色相の波",
        "打鍵ヒートマップ",
        "デジタルレイン",
        "押下で点灯 (シンプル)",
        "押下で点灯",
        "押下で点灯 (広域)",
        "押下で点灯 (広域・複数)",
        "押下で点灯 (十字)",
        "押下で点灯 (十字・複数)",
        "押下で点灯 (ネクサス)",
        "押下で点灯 (ネクサス・複数)",
        "スプラッシュ",
        "スプラッシュ (複数)",
        "単色スプラッシュ",
        "単色スプラッシュ (複数)",
    ]),
    // 公式 JSON の customKeycodes (index = QK_KB からの位置)。
    // 0 番 "RF DFU" (無線モジュールの更新モードに入るキー) は割り当て候補に出さない。
    custom: Some(("NuPhy", NUPHY_AIR60_V2_KEYS)),
};

const fn ck(index: u8, label: &'static str, short: &'static str) -> CustomKey {
    CustomKey {
        index,
        label,
        short,
    }
}

const NUPHY_AIR60_V2_KEYS: &[CustomKey] = &[
    ck(1, "USB 接続に切り替え", "USB"),
    ck(2, "2.4G 接続に切り替え", "2.4G"),
    ck(3, "Bluetooth 1 に切り替え", "BT1"),
    ck(4, "Bluetooth 2 に切り替え", "BT2"),
    ck(5, "Bluetooth 3 に切り替え", "BT3"),
    ck(6, "Mission Control (Mac Task)", "Task"),
    ck(7, "Spotlight 検索 (Mac Search)", "Srch"),
    ck(8, "Siri / 音声入力 (Mac Voice)", "Siri"),
    ck(9, "Mac Console", "Cnsl"),
    ck(10, "おやすみモード (Mac DND)", "DND"),
    ck(11, "画面全体のスクリーンショット (Mac)", "Shot"),
    ck(12, "範囲のスクリーンショット (Mac)", "ShotA"),
    ck(13, "サイドライト 明るさ +", "SL+"),
    ck(14, "サイドライト 明るさ −", "SL−"),
    ck(15, "サイドライト 次のモード", "SL▶"),
    ck(16, "サイドライト 次の色", "SL色"),
    ck(17, "サイドライト 速度 +", "SLs+"),
    ck(18, "サイドライト 速度 −", "SLs−"),
    ck(19, "工場出荷時に戻す (長押し)", "Reset"),
    ck(20, "自動スリープ切り替え", "Sleep"),
    ck(21, "電池残量の表示", "Bat"),
    ck(22, "RGB テスト (3 秒長押し)", "RGBT"),
    ck(23, "Shift+` で ~ (Tilde)", "~"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn air60_v2_layout_matches_the_official_definition() {
        let m = find("nuphy-air60-v2").expect("機種行");
        let layout = m.layout();
        // 64 キー・ANSI 60%。
        assert_eq!(layout.len(), 64);
        // マトリクス位置は重複せず、6×17 の中に収まる。
        let pos: BTreeSet<(u8, u8)> = layout.iter().map(|k| matrix_pos(k.id)).collect();
        assert_eq!(pos.len(), 64);
        assert!(pos.iter().all(|&(r, c)| r < m.rows && c < m.cols));
        // 各行の幅は 15u (段ずらしなしの 60%)。
        for y in 0..5 {
            let w: f32 = layout.iter().filter(|k| k.y == y as f32).map(|k| k.w).sum();
            assert_eq!(w, 15.0, "行 {y}");
        }
        // 公式 JSON の特徴的な位置: Esc = 0,0 / Del = 2,14 / Space = 5,6 (6.25u)。
        let at = |label: &str| layout.iter().find(|k| k.label == label).unwrap();
        assert_eq!(matrix_pos(at("Esc").id), (0, 0));
        assert_eq!(matrix_pos(at("Del").id), (2, 14));
        assert_eq!((at("Del").x, at("Del").y), (14.0, 3.0));
        let space = at("Space");
        assert_eq!(
            (matrix_pos(space.id), space.x, space.w),
            ((5, 6), 3.75, 6.25)
        );
        assert_eq!(matrix_pos(at("→").id), (5, 16));
    }

    #[test]
    fn air60_v2_tables_are_consistent() {
        let m = find("nuphy-air60-v2").unwrap();
        // 公式 JSON のエフェクトは "All Off" を含めて 41 個。
        assert_eq!(m.effects.unwrap().len(), 41);
        assert_eq!(m.layer_name(0), "L0 Mac");
        assert_eq!(m.layer_name(7), "L7");
        let (_, keys) = m.custom.unwrap();
        // 公式 JSON は 24 個 (0..=23)。0 番 (RF DFU) は出さない。
        assert!(keys.iter().all(|k| (1..24).contains(&k.index)));
        let idx: BTreeSet<u8> = keys.iter().map(|k| k.index).collect();
        assert_eq!(idx.len(), 23);
        assert!(find("unknown").is_none());
    }
}
