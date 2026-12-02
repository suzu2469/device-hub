//! 既知デバイスの対応表。
//!
//! **新しいデバイスを追加するときは、ここに 1 行足すのが最初の作業**
//! (手順全体は `docs/ADD_DEVICE.md`)。
//!
//! VID/PID は実機の列挙か、Web configurator の JS バンドル
//! (`navigator.hid.requestDevice` の filters / mouse.fit の `Config/env-models.json`) から採る。
//! 1 台のデバイスが有線・ドングル・8K ドングルで別々の PID を名乗ることがあるので、
//! それぞれ 1 行ずつ登録する (同じ model / driver を指す)。

use crate::model::{DeviceKind, DriverKind, LayoutKey, Transport};

/// 既知デバイス 1 件。
#[derive(Clone, Copy, Debug)]
pub struct KnownDevice {
    pub vid: u16,
    pub pid: u16,
    /// 設定用インターフェースの絞り込み (vendor-defined usage page)。分からなければ None。
    pub usage_page: Option<u16>,
    pub usage: Option<u16>,
    pub kind: DeviceKind,
    pub vendor: &'static str,
    /// 機種識別子 (ドライバ内で機種差を引くキー)。
    pub model: &'static str,
    /// 表示名。
    pub name: &'static str,
    pub transport: Transport,
    pub driver: DriverKind,
    /// 実機で検証済みか (false でも列挙はする。docs の対応表に反映するための印)。
    pub verified: bool,
}

const fn mf(
    pid: u16,
    model: &'static str,
    name: &'static str,
    transport: Transport,
    verified: bool,
) -> KnownDevice {
    KnownDevice {
        vid: 0x33E4,
        pid,
        usage_page: Some(0xFF02),
        usage: Some(0x02),
        kind: DeviceKind::Mouse,
        vendor: "G-Wolves",
        model,
        name,
        transport,
        driver: DriverKind::Mousefit,
        verified,
    }
}

/// Logicool (Logitech) HID++ 2.0 機種。設定は FF00:02 (long report 0x11) の 1 本で話す。
/// 名前/機種はドライバが DeviceName (0x0005) で確定するので、ここの値は確定前の仮名。
const fn logi(
    pid: u16,
    model: &'static str,
    name: &'static str,
    transport: Transport,
    verified: bool,
) -> KnownDevice {
    KnownDevice {
        vid: 0x046D,
        pid,
        usage_page: Some(0xFF00),
        usage: Some(0x02),
        kind: DeviceKind::Mouse,
        vendor: "Logicool",
        model,
        name,
        transport,
        driver: DriverKind::Hidpp,
        verified,
    }
}

/// 対応表。新デバイスはここへ追加する。
///
/// mouse.fit の PID は `https://www.mouse.fit/Config/env-models.json` (2026-11 取得) の
/// `PIDWired` / `PIDWireless` / `PIDWireless4K8K` から。usage_page/usage は
/// HTS Plus Pro 実機 (0xFF02 / 0x02) と同じと仮定 — **他機種は実機で要確認**。
pub const KNOWN: &[KnownDevice] = &[
    // ---------------------------------------------------------------- キーボード
    KnownDevice {
        vid: 0x1CA6,
        pid: 0x3009, // SU66 Max — 実機列挙で確認 (hub.xsyd.top の filters にも 12297 で載る)
        usage_page: Some(0xFFB0),
        usage: Some(0x01),
        kind: DeviceKind::Keyboard,
        vendor: "XSYD",
        model: "su66max",
        name: "SU66 Max",
        transport: Transport::Wired,
        driver: DriverKind::Xsyd,
        verified: true,
    },
    // NuPhy Air60 V2 — NuPhy 公式 VIA 定義 (nuphy-air60-v2-via.json) の 19F5:3255。
    // VIA は QMK raw HID (FF60:61、32 B) で、有線 USB のときだけ出る
    // (Bluetooth では vendor IF が無く VID/PID も 0000:0000 — 実機列挙で確認)。
    KnownDevice {
        vid: 0x19F5,
        pid: 0x3255,
        usage_page: Some(0xFF60),
        usage: Some(0x61),
        kind: DeviceKind::Keyboard,
        vendor: "NuPhy",
        model: "nuphy-air60-v2",
        name: "NuPhy Air60 V2",
        transport: Transport::Wired,
        // 実機 (fw 1.1.5・VIA 12、macOS 有線) で読み取りとキー・照明・マクロの書き込み往復を確認。
        driver: DriverKind::Via,
        verified: true,
    },
    // ---------------------------------------------------------------- マウス (mouse.fit)
    // HTS Plus Pro (PAW3955 版 JM_052_3955)。有線も report-8/EEPROM 経路 — 実機検証済。
    mf(
        0x5219,
        "hts-plus-pro",
        "HTS Plus Pro",
        Transport::Wired,
        true,
    ),
    // 3955/3950 系共通の 8K ドングル (report-8/EEPROM 経路、実機検証済)。
    // 内側の機種は問い合わせられないので model で機種差を引く。
    // 表示名はペア機種名 (受信機自体の製品文字列ではなく中身のマウス名で出す)。
    mf(
        0x3854,
        "gw-dongle-3854",
        "HTS Plus Pro",
        Transport::Wireless24G,
        true,
    ),
    // HTX Ultra = mouse.fit の "HTXU"。センサー違いで 3 系統ある。
    mf(0x5608, "htx-ultra", "HTX Ultra", Transport::Wired, false),
    mf(
        0x5617,
        "htx-ultra",
        "HTX Ultra",
        Transport::Wireless24G,
        false,
    ),
    mf(
        0x5618,
        "htx-ultra-3950",
        "HTX Ultra (3950)",
        Transport::Wired,
        false,
    ),
    mf(
        0x5619,
        "htx-ultra-3955",
        "HTX Ultra (3955)",
        Transport::Wired,
        false,
    ),
    // ---------------------------------------------------------------- USB DAC (peq.szwalkplay.com)
    // TP55 — 実機列挙: 3302:4383 if=0 up=000C u=01 "TP55"。
    // 設定は consumer control IF 上の report 0x4B (CB 系 S1 プロトコル)。
    // [1,255] でブートローダ (0666:0888 "USB20") へ移行するので注意。
    KnownDevice {
        vid: 0x3302,
        pid: 0x4383,
        usage_page: Some(0x000C),
        usage: Some(0x01),
        kind: DeviceKind::Other,
        vendor: "WalkPlay",
        model: "tp55",
        name: "TP55",
        transport: Transport::Wired,
        driver: DriverKind::Walkplay,
        verified: false,
    },
    // ATK F1 V3 ULTIMATE+ — 実機列挙 373b:12a7。config = ff02/u2 (report-8/EEPROM)。
    // 製品文字列 "ATK F1 V3 ULTIMATE+"。CID/MID=1,62 (公式 DB と一致)。
    KnownDevice {
        vid: 0x373B,
        pid: 0x12A7,
        usage_page: Some(0xFF02),
        usage: Some(0x02),
        kind: DeviceKind::Mouse,
        vendor: "ATK",
        model: "atk-f1v3u",
        name: "ATK F1 V3 ULTIMATE+",
        transport: Transport::Wired,
        driver: DriverKind::Atk,
        verified: true,
    },
    // ATK 8K ドングル "Wireless mouse 8k dongle-L" (373b:1278)。
    // 同じ 16B/report-8 プロトコルを中継 — 内側の機種は cmd16 CID/MID で確定。
    // マウス休眠中は中継コマンドがタイムアウトする (ドングル自身の cmd29 等は応答)。
    KnownDevice {
        vid: 0x373B,
        pid: 0x1278,
        usage_page: Some(0xFF02),
        usage: Some(0x02),
        kind: DeviceKind::Mouse,
        vendor: "ATK",
        model: "atk-dongle",
        name: "ATK ワイヤレスドングル",
        transport: Transport::Wireless24G,
        driver: DriverKind::Atk,
        verified: true,
    },
    // ---------------------------------------------------------------- マウス (lamzu.net)
    // LAMZU Maya X V2 (LM20) 有線 — 実機列挙 37b0:0044。
    // 設定 = if2 FFFF/00 の 64B feature report、通知 = if1 FFA0/01 input report。
    KnownDevice {
        vid: 0x37B0,
        pid: 0x0044,
        usage_page: Some(0xFFFF),
        usage: Some(0x00),
        kind: DeviceKind::Mouse,
        vendor: "LAMZU",
        model: "maya-x-v2",
        name: "LAMZU MAYA X V2",
        transport: Transport::Wired,
        driver: DriverKind::Lamzu,
        verified: true,
    },
    // LAMZU Orbital 8K ドングル (37b0:0048) — 同じ FFFF:00 feature /
    // FFA0:01 通知レイアウトでマウス設定を中継する (実機列挙で確認)。
    KnownDevice {
        vid: 0x37B0,
        pid: 0x0048,
        usage_page: Some(0xFFFF),
        usage: Some(0x00),
        kind: DeviceKind::Mouse,
        vendor: "LAMZU",
        model: "lamzu-dongle",
        // 初期値は受信機名 — ドライバが GetDevicePID でペア先を確定してから
        // info.name/model を製品名 (例: LAMZU Maya X V2 / maya-x-v2) に確定する。
        name: "LAMZU 8K レシーバー",
        transport: Transport::Wireless24G,
        driver: DriverKind::Lamzu,
        verified: true,
    },
    // 同じ LM20 世代 (公式 env-models.json)。プロトコルは MAYA X V2 と共通 — 実機未確認。
    KnownDevice {
        vid: 0x37B0,
        pid: 0x0050,
        usage_page: Some(0xFFFF),
        usage: Some(0x00),
        kind: DeviceKind::Mouse,
        vendor: "LAMZU",
        model: "maya-v2",
        name: "LAMZU MAYA V2",
        transport: Transport::Wired,
        driver: DriverKind::Lamzu,
        verified: false,
    },
    // 同じ LM20 世代 (公式 env-models.json)。プロトコルは MAYA X V2 と共通 — 実機未確認。
    KnownDevice {
        vid: 0x37B0,
        pid: 0x0052,
        usage_page: Some(0xFFFF),
        usage: Some(0x00),
        kind: DeviceKind::Mouse,
        vendor: "LAMZU",
        model: "maya-m",
        name: "LAMZU MAYA M",
        transport: Transport::Wired,
        driver: DriverKind::Lamzu,
        verified: false,
    },
    // 同じ LM20 世代 (公式 env-models.json)。プロトコルは MAYA X V2 と共通 — 実機未確認。
    KnownDevice {
        vid: 0x37B0,
        pid: 0x0056,
        usage_page: Some(0xFFFF),
        usage: Some(0x00),
        kind: DeviceKind::Mouse,
        vendor: "LAMZU",
        model: "orcus-v2",
        name: "LAMZU ORCUS V2",
        transport: Transport::Wired,
        driver: DriverKind::Lamzu,
        verified: false,
    },
    // 同じ LM20 世代 (公式 env-models.json)。プロトコルは MAYA X V2 と共通 — 実機未確認。
    KnownDevice {
        vid: 0x37B0,
        pid: 0x0046,
        usage_page: Some(0xFFFF),
        usage: Some(0x00),
        kind: DeviceKind::Mouse,
        vendor: "LAMZU",
        model: "atlantis-mini-v2",
        name: "LAMZU ATLANTIS MINI V2",
        transport: Transport::Wired,
        driver: DriverKind::Lamzu,
        verified: false,
    },
    // ATLANTIS MINI V2 用の 8K 受信機 (公式 _8KDongle=0054)。ペア先は GetDevicePID で判定。
    KnownDevice {
        vid: 0x37B0,
        pid: 0x0054,
        usage_page: Some(0xFFFF),
        usage: Some(0x00),
        kind: DeviceKind::Mouse,
        vendor: "LAMZU",
        model: "lamzu-dongle",
        name: "LAMZU 8K レシーバー",
        transport: Transport::Wireless24G,
        driver: DriverKind::Lamzu,
        verified: false,
    },
    // ---------------------------------------------------------------- マウス (Logicool HID++ 2.0)
    // LIGHTSPEED レシーバー。ペア先 (device index 1) の機種名はドライバが DeviceName で確定する。
    // C539 = G Pro Wireless のレシーバー (実機で読み取り検証済)。他は Solaar の LIGHTSPEED
    // 受信機表 (base_usb.py) の PID — 実機未確認 (表にある C541 は未登録)。
    logi(
        0xC539,
        "logi-lightspeed",
        "LIGHTSPEED レシーバー",
        Transport::Wireless24G,
        true,
    ),
    logi(
        0xC53A,
        "logi-lightspeed",
        "LIGHTSPEED レシーバー",
        Transport::Wireless24G,
        false,
    ),
    logi(
        0xC53D,
        "logi-lightspeed",
        "LIGHTSPEED レシーバー",
        Transport::Wireless24G,
        false,
    ),
    logi(
        0xC53F,
        "logi-lightspeed",
        "LIGHTSPEED レシーバー",
        Transport::Wireless24G,
        false,
    ),
    logi(
        0xC545,
        "logi-lightspeed",
        "LIGHTSPEED レシーバー",
        Transport::Wireless24G,
        false,
    ),
    logi(
        0xC547,
        "logi-lightspeed",
        "LIGHTSPEED レシーバー",
        Transport::Wireless24G,
        false,
    ),
    logi(
        0xC54D,
        "logi-lightspeed",
        "LIGHTSPEED レシーバー",
        Transport::Wireless24G,
        false,
    ),
    // 有線 HID++ 2.0 マウス (device index 0xFF)。libratbag data/devices/*.device の
    // Driver=hidpp20 / DeviceType=mouse の usb:046d:cXXX から生成 — いずれも実機未確認。
    // 「(有線)」は無線マウスをケーブルでつないだときの PID。
    logi(
        0xC077,
        "logi-mx-vertical",
        "MX Vertical (有線)",
        Transport::Wired,
        false,
    ),
    logi(
        0xC07D,
        "logi-g502-proteus-core",
        "G502 Proteus Core",
        Transport::Wired,
        false,
    ),
    logi(
        0xC07E,
        "logi-g402",
        "G402 Gaming Mouse",
        Transport::Wired,
        false,
    ),
    logi(
        0xC07F,
        "logi-g302",
        "Gaming Mouse G302",
        Transport::Wired,
        false,
    ),
    logi(
        0xC080,
        "logi-g303",
        "Gaming Mouse G303",
        Transport::Wired,
        false,
    ),
    logi(0xC081, "logi-g900", "G900 (有線)", Transport::Wired, false),
    logi(
        0xC082,
        "logi-g403-wireless",
        "G403 Wireless (有線)",
        Transport::Wired,
        false,
    ),
    logi(0xC083, "logi-g403", "G403", Transport::Wired, false),
    logi(
        0xC084,
        "logi-g102-g203",
        "Gaming Mouse G102/G103/G203",
        Transport::Wired,
        false,
    ),
    logi(
        0xC085,
        "logi-g-pro",
        "Gaming Mouse G Pro",
        Transport::Wired,
        false,
    ),
    logi(0xC086, "logi-g903", "G903 (有線)", Transport::Wired, false),
    logi(0xC087, "logi-g703", "G703 (有線)", Transport::Wired, false),
    logi(
        0xC088,
        "logi-g-pro-wireless",
        "G Pro Wireless (有線)",
        Transport::Wired,
        false,
    ),
    logi(
        0xC08A,
        "logi-mx-vertical",
        "MX Vertical (有線)",
        Transport::Wired,
        false,
    ),
    logi(
        0xC08B,
        "logi-g502-hero",
        "G502 Hero",
        Transport::Wired,
        false,
    ),
    logi(
        0xC08C,
        "logi-g-pro",
        "Gaming Mouse G Pro",
        Transport::Wired,
        false,
    ),
    logi(
        0xC08D,
        "logi-g502-hero-wireless",
        "G502 Hero Wireless (有線)",
        Transport::Wired,
        false,
    ),
    logi(0xC08E, "logi-mx518", "MX518", Transport::Wired, false),
    logi(
        0xC08F,
        "logi-g403-hero",
        "G403 Hero",
        Transport::Wired,
        false,
    ),
    logi(
        0xC090,
        "logi-g703-hero",
        "G703 Hero (有線)",
        Transport::Wired,
        false,
    ),
    logi(
        0xC091,
        "logi-g903-hero",
        "G903 Hero (有線)",
        Transport::Wired,
        false,
    ),
    logi(
        0xC092,
        "logi-g102-g203",
        "Gaming Mouse G102/G103/G203",
        Transport::Wired,
        false,
    ),
    logi(0xC093, "logi-m500s", "M500s", Transport::Wired, false),
    logi(
        0xC094,
        "logi-g-pro-x-wireless-superlight",
        "G Pro X Wireless Superlight (有線)",
        Transport::Wired,
        false,
    ),
    logi(
        0xC095,
        "logi-g502-x-plus",
        "G502 X PLUS (有線)",
        Transport::Wired,
        false,
    ),
    logi(0xC096, "logi-g705", "G705 (有線)", Transport::Wired, false),
    logi(
        0xC097,
        "logi-g303-shroud",
        "G303 Shroud Edition",
        Transport::Wired,
        false,
    ),
    logi(
        0xC098,
        "logi-g502-x-wireless",
        "G502 X Wireless (有線)",
        Transport::Wired,
        false,
    ),
    logi(0xC099, "logi-g502-x", "G502 X", Transport::Wired, false),
    logi(
        0xC09D,
        "logi-g102-g203",
        "Gaming Mouse G102/G103/G203",
        Transport::Wired,
        false,
    ),
    logi(
        0xC332,
        "logi-g502-proteus-spectrum",
        "G502 Proteus Spectrum",
        Transport::Wired,
        false,
    ),
    // G600 は HID++ を話さない — if=1 の FF80:80 で独自の feature report (0xF0 / 0xF3–0xF5)。
    // 読み取りは実機で確認。書き込みはオペレーターが実機 E2E で確かめる。
    KnownDevice {
        vid: 0x046D,
        pid: 0xC24A,
        usage_page: Some(0xFF80),
        usage: Some(0x80),
        kind: DeviceKind::Mouse,
        vendor: "Logicool",
        model: "logi-g600",
        name: "G600",
        transport: Transport::Wired,
        driver: DriverKind::G600,
        verified: true,
    },
];

/// 列挙結果 (VID/PID/usage) に合う既知デバイス。`0xFFFF` のプレースホルダは一致しない。
pub fn match_device(
    vid: u16,
    pid: u16,
    usage_page: u16,
    usage: u16,
) -> Option<&'static KnownDevice> {
    KNOWN.iter().find(|k| {
        k.vid == vid
            && k.pid == pid
            && k.vid != 0xFFFF
            && k.usage_page.is_none_or(|p| p == usage_page)
            && k.usage.is_none_or(|u| u == usage)
    })
}

// ------------------------------------------------------------------ Bluetooth (電池だけ)

/// Bluetooth では設定用の IF を出さない機種 (`DriverKind::BtBattery`)。電池残量だけを表示する。
/// macOS の HID 列挙は Bluetooth 機器の VID/PID を 0000:0000 で返すので、製品名で照合する。
#[derive(Clone, Copy, Debug)]
pub struct BtModel {
    /// 製品名 (前後の空白・全角空白を除いたもの) の先頭。
    pub name_prefix: &'static str,
    pub vendor: &'static str,
    /// 機種識別子。有線の行とは別にする (プリセットは model ごとに保存されるため)。
    pub model: &'static str,
    /// 表示名。
    pub name: &'static str,
    pub kind: DeviceKind,
}

/// Bluetooth の対応表。
pub const BT_MODELS: &[BtModel] = &[
    // NuPhy Air60 V2 — Bluetooth の製品名は "NuPhy Air60 V2 Bluetooth" の後に空白・全角空白 (U+3000)・空白が付く
    // (macOS の hidapi 列挙と system_profiler で確認)。VIA の IF (FF60) は出ないので設定はできない。
    BtModel {
        name_prefix: "NuPhy Air60 V2 Bluetooth",
        vendor: "NuPhy",
        model: "nuphy-air60-v2-bt",
        name: "NuPhy Air60 V2",
        kind: DeviceKind::Keyboard,
    },
];

/// 製品名 (HID の product string / system_profiler の機器名) に合う Bluetooth 機種。
pub fn match_bt(product: &str) -> Option<&'static BtModel> {
    let name = product.trim();
    BT_MODELS.iter().find(|m| name.starts_with(m.name_prefix))
}

// ------------------------------------------------------------------ レイアウト

/// su66max の物理レイアウト (実機マトリクスから導出: 15col×5row + 分割スペース)。
///
/// `index` = プロトコルのマトリクス番号 `(matrix_row << 4) | matrix_col`
/// (matrix_row は 1..=5、col は 0..=14 — 実機 dump で確定)。
/// 見た目の x/y/w は 65% 標準の推定配置。SU66MAX_MATRIX が index→(row,col) の対応表。
pub fn su66max_layout() -> Vec<LayoutKey> {
    fn k(row: u8, col: u8, x: f32, y: f32, w: f32, label: &str) -> LayoutKey {
        LayoutKey {
            id: ((row as u16) << 4) | col as u16,
            x,
            y,
            w,
            h: 1.0,
            label: label.into(),
        }
    }
    vec![
        // Row 0: Esc + 数字段 + Backspace (右列キー無し)
        k(1, 0, 0.0, 0.0, 1.0, "Esc"),
        k(1, 1, 1.0, 0.0, 1.0, "1"),
        k(1, 2, 2.0, 0.0, 1.0, "2"),
        k(1, 3, 3.0, 0.0, 1.0, "3"),
        k(1, 4, 4.0, 0.0, 1.0, "4"),
        k(1, 5, 5.0, 0.0, 1.0, "5"),
        k(1, 6, 6.0, 0.0, 1.0, "6"),
        k(1, 7, 7.0, 0.0, 1.0, "7"),
        k(1, 8, 8.0, 0.0, 1.0, "8"),
        k(1, 9, 9.0, 0.0, 1.0, "9"),
        k(1, 10, 10.0, 0.0, 1.0, "0"),
        k(1, 11, 11.0, 0.0, 1.0, "-"),
        k(1, 12, 12.0, 0.0, 1.0, "="),
        k(1, 13, 13.0, 0.0, 2.0, "Backspace"),
        // Row 1: Tab + QWERTY
        k(2, 0, 0.0, 1.0, 1.5, "Tab"),
        k(2, 1, 1.5, 1.0, 1.0, "Q"),
        k(2, 2, 2.5, 1.0, 1.0, "W"),
        k(2, 3, 3.5, 1.0, 1.0, "E"),
        k(2, 4, 4.5, 1.0, 1.0, "R"),
        k(2, 5, 5.5, 1.0, 1.0, "T"),
        k(2, 6, 6.5, 1.0, 1.0, "Y"),
        k(2, 7, 7.5, 1.0, 1.0, "U"),
        k(2, 8, 8.5, 1.0, 1.0, "I"),
        k(2, 9, 9.5, 1.0, 1.0, "O"),
        k(2, 10, 10.5, 1.0, 1.0, "P"),
        k(2, 11, 11.5, 1.0, 1.0, "["),
        k(2, 12, 12.5, 1.0, 1.0, "]"),
        k(2, 13, 13.5, 1.0, 1.5, "\\"),
        // Row 2: Caps + ASDF + Enter
        k(3, 0, 0.0, 2.0, 1.75, "Caps"),
        k(3, 1, 1.75, 2.0, 1.0, "A"),
        k(3, 2, 2.75, 2.0, 1.0, "S"),
        k(3, 3, 3.75, 2.0, 1.0, "D"),
        k(3, 4, 4.75, 2.0, 1.0, "F"),
        k(3, 5, 5.75, 2.0, 1.0, "G"),
        k(3, 6, 6.75, 2.0, 1.0, "H"),
        k(3, 7, 7.75, 2.0, 1.0, "J"),
        k(3, 8, 8.75, 2.0, 1.0, "K"),
        k(3, 9, 9.75, 2.0, 1.0, "L"),
        k(3, 10, 10.75, 2.0, 1.0, ";"),
        k(3, 11, 11.75, 2.0, 1.0, "'"),
        k(3, 13, 12.75, 2.0, 2.25, "Enter"),
        // Row 3: LShift + ZXCV + RShift + ↑ + Del — GH60 15u の矢印付き行
        // (実機と同じ 1.75 Shift / 1.25 RShift / 1u の右列)。
        k(4, 0, 0.0, 3.0, 1.75, "LShift"),
        k(4, 2, 1.75, 3.0, 1.0, "Z"),
        k(4, 3, 2.75, 3.0, 1.0, "X"),
        k(4, 4, 3.75, 3.0, 1.0, "C"),
        k(4, 5, 4.75, 3.0, 1.0, "V"),
        k(4, 6, 5.75, 3.0, 1.0, "B"),
        k(4, 7, 6.75, 3.0, 1.0, "N"),
        k(4, 8, 7.75, 3.0, 1.0, "M"),
        k(4, 9, 8.75, 3.0, 1.0, ","),
        k(4, 10, 9.75, 3.0, 1.0, "."),
        k(4, 11, 10.75, 3.0, 1.0, "/"),
        k(4, 12, 11.75, 3.0, 1.25, "RShift"),
        k(4, 13, 13.0, 3.0, 1.0, "↑"),
        k(4, 14, 14.0, 3.0, 1.0, "Del"),
        // Row 4: 修飾 + 分割 Space (実機仕様 2.25+1.75+2.25) + RAlt/Fn + ←↓→
        k(5, 0, 0.0, 4.0, 1.25, "LCtrl"),
        k(5, 1, 1.25, 4.0, 1.25, "LWin"),
        k(5, 2, 2.5, 4.0, 1.25, "LAlt"),
        k(5, 4, 3.75, 4.0, 2.25, "Space"),
        k(5, 6, 6.0, 4.0, 1.75, "Space"),
        k(5, 8, 7.75, 4.0, 2.25, "Space"),
        k(5, 9, 10.0, 4.0, 1.0, "RAlt"),
        k(5, 10, 11.0, 4.0, 1.0, "Fn"),
        k(5, 12, 12.0, 4.0, 1.0, "←"),
        k(5, 13, 13.0, 4.0, 1.0, "↓"),
        k(5, 14, 14.0, 4.0, 1.0, "→"),
    ]
}

/// su66max_layout の id → (matrix_row, matrix_col)。
/// キーコードストリーム上の位置は `row * 30 + col` (30B 行×最大 8 行)。
pub fn su66max_matrix_pos(id: u16) -> (u8, u8) {
    ((id >> 4) as u8, (id & 0x0f) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vid_pid_usage_is_unique() {
        for (i, a) in KNOWN.iter().enumerate() {
            for b in &KNOWN[i + 1..] {
                assert!(
                    !(a.vid == b.vid && a.pid == b.pid && a.usage_page == b.usage_page),
                    "重複: {:04x}:{:04x}",
                    a.vid,
                    a.pid
                );
            }
        }
    }

    #[test]
    fn lightspeed_receiver_matches_long_collection_only() {
        let d = match_device(0x046D, 0xC539, 0xFF00, 0x02).expect("C539 FF00:02");
        assert_eq!(d.driver, DriverKind::Hidpp);
        assert_eq!(d.transport, Transport::Wireless24G);
        // short (FF00:01) / FF00:04 コレクションは開かない。
        assert!(match_device(0x046D, 0xC539, 0xFF00, 0x01).is_none());
        assert!(match_device(0x046D, 0xC539, 0xFF00, 0x04).is_none());
        // G600 (c24a) は HID++ ではなく独自ドライバ。設定用の FF80:80 だけを開く。
        let g600 = match_device(0x046D, 0xC24A, 0xFF80, 0x80).expect("G600 FF80:80");
        assert_eq!(g600.driver, DriverKind::G600);
        assert!(match_device(0x046D, 0xC24A, 0x0001, 0x02).is_none());
        let wired = match_device(0x046D, 0xC088, 0xFF00, 0x02).expect("G Pro Wireless 有線");
        assert_eq!(wired.name, "G Pro Wireless (有線)");
        assert_eq!(wired.transport, Transport::Wired);
    }

    #[test]
    fn air60_v2_matches_the_via_collection_only() {
        let d = match_device(0x19F5, 0x3255, 0xFF60, 0x61).expect("Air60 V2 FF60:61");
        assert_eq!(d.driver, DriverKind::Via);
        assert_eq!(d.transport, Transport::Wired);
        assert_eq!(d.kind, DeviceKind::Keyboard);
        // キー入力 (0001:06)・メディア (000C:01) のコレクションは開かない。
        assert!(match_device(0x19F5, 0x3255, 0x0001, 0x06).is_none());
        assert!(match_device(0x19F5, 0x3255, 0x000C, 0x01).is_none());
    }

    #[test]
    fn air60_v2_bluetooth_name_matches_despite_the_trailing_ideographic_space() {
        // 実機の製品名そのまま (空白 + U+3000 + 空白で終わる)。
        let m = match_bt("NuPhy Air60 V2 Bluetooth \u{3000} ").expect("Bluetooth 名");
        assert_eq!(m.name, "NuPhy Air60 V2");
        assert_eq!(m.kind, DeviceKind::Keyboard);
        // 有線の機種とプリセットを分ける。
        assert_ne!(
            Some(m.model),
            match_device(0x19F5, 0x3255, 0xFF60, 0x61).map(|k| k.model)
        );
        // 有線の製品名や別の機器は対象外。
        assert!(match_bt("NuPhy Air60 V2").is_none());
        assert!(match_bt("HHKB-Hybrid_1").is_none());
        assert!(match_bt("").is_none());
    }
}
