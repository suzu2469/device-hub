//! Bluetooth 接続で設定用 IF を出さない機種 (`DriverKind::BtBattery`)。
//!
//! 設定はできないので、OS が知っている電池残量だけを返す (macOS のみ)。出どころは 2 つ:
//!
//! 1. OS の電源一覧 (IOKit IOPowerSources。`pmset -g accps` と同じ一覧)。プロセス内で数 ms。
//!    Bluetooth LE の電池サービスの値がここに載る。
//! 2. `system_profiler SPBluetoothDataType -json` の `device_connected` の
//!    `device_batteryLevelMain` (`"100%"`)。1 に残量が無いときだけ聞く (プロセスを起こすため)。
//!    実機 (Air60 V2) では接続中でもこの行が無い時間が長かった (1 には残量があった)。
//!
//! どちらにも残量が無ければ「不明」として扱い、デバイスは一覧に残す。IORegistry の HID 機器には
//! 電池の値が載らない (実機で確認)。機種は registry の `BT_MODELS` で製品名から引く。

use devhub_core::backend::*;
use devhub_core::model::*;
use devhub_core::registry::{self, BtModel};

/// OS が報告する、接続中の Bluetooth 機器 1 台分の電池。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BtBattery {
    /// 機器名 (OS の表示のまま。前後の空白も落とさない)。
    pub name: String,
    /// 0..=100。報告が無ければ None。
    pub percent: Option<u8>,
    /// 充電中 (system_profiler は報告しないので常に false)。
    pub charging: bool,
}

// ------------------------------------------------------------------ system_profiler

/// `system_profiler SPBluetoothDataType -json` の出力から、接続中の機器だけを取り出す。
pub fn parse_system_profiler(json: &str) -> HubResult<Vec<BtBattery>> {
    let v: serde_json::Value = serde_json::from_str(json)
        .map_err(|e| HubError::Protocol(format!("system_profiler の JSON: {e}")))?;
    let controllers = v.get("SPBluetoothDataType").and_then(|x| x.as_array());
    let mut out = vec![];
    for c in controllers.into_iter().flatten() {
        let connected = c.get("device_connected").and_then(|x| x.as_array());
        // 機器 1 台は {"機器名": {属性}} の 1 要素のオブジェクト。
        for entry in connected
            .into_iter()
            .flatten()
            .filter_map(|e| e.as_object())
        {
            for (name, props) in entry {
                let percent = props
                    .get("device_batteryLevelMain")
                    .and_then(|x| x.as_str())
                    .and_then(parse_percent);
                out.push(BtBattery {
                    name: name.clone(),
                    percent,
                    charging: false,
                });
            }
        }
    }
    Ok(out)
}

/// `"100%"` → 100。数字でない・100 を超えるときは None。
fn parse_percent(s: &str) -> Option<u8> {
    let n: u8 = s.trim().trim_end_matches('%').trim().parse().ok()?;
    (n <= 100).then_some(n)
}

/// system_profiler に接続中の Bluetooth 機器を聞く (実測 0.13 秒)。
/// プロセスを起こすので UI スレッドからは呼ばない (デバイスのワーカーと example から呼ぶ)。
pub fn system_profiler() -> HubResult<Vec<BtBattery>> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/sbin/system_profiler")
            .args(["SPBluetoothDataType", "-json", "-detailLevel", "mini"])
            .output()
            .map_err(|e| HubError::Io(format!("system_profiler: {e}")))?;
        if !out.status.success() {
            return Err(HubError::Io(format!("system_profiler: {}", out.status)));
        }
        parse_system_profiler(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(not(target_os = "macos"))]
    Err(HubError::Unsupported("Bluetooth の電池残量 (macOS のみ)"))
}

// ------------------------------------------------------------------ IOPowerSources

/// IOPowerSources の 1 件 (説明の辞書から必要な値だけを Rust の型にしたもの)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PowerSource {
    /// `Name`。
    pub name: String,
    /// `Current Capacity` / `Max Capacity` (アクセサリは % そのもので、Max は 100)。
    pub current: Option<i64>,
    pub max: Option<i64>,
    /// `Is Charging`。
    pub is_charging: Option<bool>,
    /// `Power Source State` (`"Battery Power"` / `"AC Power"`)。
    pub state: Option<String>,
}

impl PowerSource {
    pub fn to_battery(&self) -> BtBattery {
        let percent = match (self.current, self.max) {
            (Some(c), Some(m)) if c >= 0 && m > 0 => u8::try_from((c * 100 + m / 2) / m).ok(),
            (Some(c), None) => u8::try_from(c).ok(),
            _ => None,
        }
        .filter(|p| *p <= 100);
        // 充電中の印が無い版では、外部電源につながっていることで代える。
        let charging = self
            .is_charging
            .unwrap_or(self.state.as_deref() == Some("AC Power"));
        BtBattery {
            name: self.name.clone(),
            percent,
            charging,
        }
    }
}

/// OS の電源一覧のうちアクセサリ (Bluetooth の機器など)。取れなければ空。macOS 以外も空。
pub fn power_sources() -> Vec<BtBattery> {
    #[cfg(target_os = "macos")]
    {
        iops::accessories()
            .iter()
            .map(PowerSource::to_battery)
            .collect()
    }
    #[cfg(not(target_os = "macos"))]
    vec![]
}

#[cfg(target_os = "macos")]
mod iops {
    use super::PowerSource;
    use core_foundation::array::{CFArray, CFArrayRef};
    use core_foundation::base::{CFType, CFTypeRef, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFString;
    use std::ffi::{c_char, c_void};

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOPSCopyPowerSourcesList(blob: CFTypeRef) -> CFArrayRef;
        fn IOPSGetPowerSourceDescription(blob: CFTypeRef, ps: CFTypeRef) -> CFDictionaryRef;
    }

    extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    /// dlfcn.h の `RTLD_DEFAULT` (macOS では -2)。
    const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
    /// `IOPSCopyPowerSourcesByType` の種別。公開ヘッダに無いので実機で確かめた値:
    /// 0 = 全部、1 = 内蔵電池、2 = UPS、3 = 内蔵 + UPS、4 = アクセサリ。
    const SOURCE_ACCESSORIES: i32 = 4;

    type CopyByType = unsafe extern "C" fn(i32) -> CFTypeRef;

    /// 公開 API (`IOPSCopyPowerSourcesInfo`) は内蔵電池と UPS しか返さないので、`pmset -g accps` と同じ
    /// 非公開の `IOPSCopyPowerSourcesByType` を実行時に名前で引く (リンク時に要求すると、将来の macOS で
    /// 消えたときにアプリ全体が起動しなくなる)。見つからなければ空を返す。
    pub fn accessories() -> Vec<PowerSource> {
        // SAFETY: dlsym は NUL 終端の名前を読むだけ。
        let sym = unsafe { dlsym(RTLD_DEFAULT, c"IOPSCopyPowerSourcesByType".as_ptr()) };
        if sym.is_null() {
            return vec![];
        }
        // SAFETY: IOKit の宣言 `CFTypeRef IOPSCopyPowerSourcesByType(int)` と同じ形。
        let copy_by_type = unsafe { std::mem::transmute::<*mut c_void, CopyByType>(sym) };
        // SAFETY: 戻り値は Copy 規則 (こちらが解放する)。null は弾く。
        let blob = unsafe { copy_by_type(SOURCE_ACCESSORIES) };
        if blob.is_null() {
            return vec![];
        }
        let blob = unsafe { CFType::wrap_under_create_rule(blob) };
        // SAFETY: blob は生きている。一覧は Copy 規則。
        let list = unsafe { IOPSCopyPowerSourcesList(blob.as_CFTypeRef()) };
        if list.is_null() {
            return vec![];
        }
        let list: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(list) };
        list.iter()
            .filter_map(|ps| {
                // SAFETY: 説明の辞書は Get 規則 (blob が持っている。解放しない)。
                let d = unsafe {
                    IOPSGetPowerSourceDescription(blob.as_CFTypeRef(), ps.as_CFTypeRef())
                };
                if d.is_null() {
                    return None;
                }
                let d: CFDictionary<CFString, CFType> =
                    unsafe { CFDictionary::wrap_under_get_rule(d) };
                let get =
                    |k: &'static str| d.find(CFString::from_static_string(k)).map(|v| v.clone());
                let num = |k| {
                    get(k)
                        .and_then(|v| v.downcast::<CFNumber>())
                        .and_then(|n| n.to_i64())
                };
                let text = |k| {
                    get(k)
                        .and_then(|v| v.downcast::<CFString>())
                        .map(|s| s.to_string())
                };
                Some(PowerSource {
                    name: text("Name")?,
                    current: num("Current Capacity"),
                    max: num("Max Capacity"),
                    is_charging: get("Is Charging")
                        .and_then(|v| v.downcast::<CFBoolean>())
                        .map(bool::from),
                    state: text("Power Source State"),
                })
            })
            .collect()
    }
}

// ------------------------------------------------------------------ 照合

/// 一覧のうち、機種 `m` に当たる機器の電池。一覧に居なければ None (OS が接続を知らない)。
/// 居るが残量の報告が無いときは `percent: None` (不明)。
pub fn battery_of(list: &[BtBattery], m: &BtModel) -> Option<Battery> {
    list.iter()
        .find(|b| registry::match_bt(&b.name).is_some_and(|x| x.model == m.model))
        .map(|b| Battery {
            percent: b.percent,
            charging: b.charging,
        })
}

/// 残量が分かるほうを採る。`first` に残量があれば `second` は呼ばない (プロセスを起こさない)。
/// どちらにも残量が無ければ、居るほうの「不明」を返す。
pub fn prefer_known(
    first: Option<Battery>,
    second: impl FnOnce() -> Option<Battery>,
) -> Option<Battery> {
    if first.is_some_and(|b| b.percent.is_some()) {
        return first;
    }
    let second = second();
    second.filter(|b| b.percent.is_some()).or(first).or(second)
}

/// 機種 `m` の電池を OS から読む (IOPowerSources → 残量が無ければ system_profiler)。
pub fn read_battery(m: &BtModel) -> Option<Battery> {
    prefer_known(battery_of(&power_sources(), m), || {
        system_profiler().ok().and_then(|l| battery_of(&l, m))
    })
}

// ------------------------------------------------------------------ 一覧とドライバ

/// デバイス画面の先頭に出す案内 (`Capabilities::notice`)。
const NOTICE: &str = "Bluetooth で接続中です。この接続では電池残量だけを表示します。\
キーマップ・ライティング・マクロを変えるには、USB-C ケーブルでつないで有線モードにしてください。";

/// HID の製品名 (列挙結果) から、一覧に出す Bluetooth 機種を拾う。1 台が複数のコレクション
/// (キー入力・メディア・マウス…) で同じ名前を名乗るので、機種ごとに 1 件にまとめる。
pub fn detect<'a>(products: impl IntoIterator<Item = &'a str>) -> Vec<&'static BtModel> {
    let mut out: Vec<&'static BtModel> = vec![];
    for m in products.into_iter().filter_map(registry::match_bt) {
        if !out.iter().any(|o| o.model == m.model) {
            out.push(m);
        }
    }
    out
}

/// `bt:<model>`。機種ごとに 1 台 (同じ機種を 2 台つなぐことは想定しない)。
pub fn device_id(m: &BtModel) -> DeviceId {
    DeviceId(format!("bt:{}", m.model))
}

/// `bt:<model>` → 機種。
pub fn model_of(id: &DeviceId) -> Option<&'static BtModel> {
    let model = id.0.strip_prefix("bt:")?;
    registry::BT_MODELS.iter().find(|m| m.model == model)
}

/// 一覧に出す名札。VID/PID は macOS の列挙どおり 0000:0000 (Bluetooth では取れない)。
pub fn device_info(m: &BtModel, battery: Option<Battery>) -> DeviceInfo {
    DeviceInfo {
        id: device_id(m),
        kind: m.kind,
        name: m.name.into(),
        vendor: m.vendor.into(),
        model: m.model.into(),
        vid: 0,
        pid: 0,
        transport: Transport::Bluetooth,
        firmware: None,
        dongle_firmware: None,
        serial: None,
        driver: DriverKind::BtBattery,
        battery,
        supported: true,
        asleep: false,
        board_id: None,
    }
}

/// 電池だけを返すドライバ。HID は開かず、状態も持たない。
pub struct BtDriver {
    model: &'static BtModel,
    info: DeviceInfo,
}

/// 開く = OS に 1 回問い合わせて、開いた直後から残量を出せるようにする。問い合わせが
/// 失敗しても開く (残量は不明のまま。UI が 30 秒ごとに呼ぶ `battery()` で取り直す)。
pub fn open(m: &'static BtModel) -> BtDriver {
    BtDriver::new(m, read_battery(m))
}

impl BtDriver {
    pub fn new(model: &'static BtModel, battery: Option<Battery>) -> Self {
        Self {
            model,
            info: device_info(model, battery),
        }
    }
}

impl DeviceDriver for BtDriver {
    fn info(&self) -> DeviceInfo {
        self.info.clone()
    }

    fn caps(&self) -> Capabilities {
        Capabilities {
            battery: true,
            notice: Some(NOTICE.into()),
            ..Capabilities::empty()
        }
    }

    fn read(&self) -> HubResult<DeviceState> {
        Ok(DeviceState {
            profile: ProfileState::default(),
            settings: Default::default(),
            mouse: None,
            keyboard: None,
            lighting: Default::default(),
            peq: None,
        })
    }

    fn apply(&self, _change: &Change) -> HubResult<()> {
        Err(HubError::Unsupported("Bluetooth 接続中の設定変更"))
    }

    /// OS が接続を知らなければ Disconnected (UI は前の値を残す)。
    fn battery(&self) -> HubResult<Battery> {
        read_battery(self.model).ok_or(HubError::Disconnected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 手で作った見本 (fixtures/bluetooth/README.md)。接続中 = 架空のヘッドセットと NuPhy、
    /// 未接続 = 電池の行がある架空のマウス。
    const FIXTURE: &str = include_str!("../fixtures/bluetooth/system_profiler.json");

    fn air60() -> &'static BtModel {
        registry::match_bt("NuPhy Air60 V2 Bluetooth").expect("BT_MODELS の NuPhy")
    }

    #[test]
    fn one_entry_per_keyboard_across_its_hid_collections() {
        // Bluetooth 接続の Air60 V2 は 5 つのコレクションで同じ名前を名乗る (実機列挙)。
        let name = "NuPhy Air60 V2 Bluetooth \u{3000} ";
        let found = detect([
            name,
            name,
            name,
            name,
            name,
            "NuPhy Air60 V2",
            "Example Mouse",
        ]);
        assert_eq!(found.len(), 1);
        let info = device_info(found[0], None);
        assert_eq!(info.id.0, "bt:nuphy-air60-v2-bt");
        assert_eq!(info.name, "NuPhy Air60 V2");
        assert_eq!(info.kind, DeviceKind::Keyboard);
        assert_eq!(info.transport, Transport::Bluetooth);
        assert_eq!(info.driver, DriverKind::BtBattery);
        assert!(info.supported);
        // driver() は ID から同じ機種を引く。HID の ID は対象外。
        assert_eq!(model_of(&info.id).map(|m| m.model), Some(found[0].model));
        assert!(model_of(&DeviceId("hid:19f5:3255:x".into())).is_none());
    }

    #[test]
    fn driver_declares_only_the_battery_and_the_wired_mode_notice() {
        let full = Battery {
            percent: Some(100),
            charging: false,
        };
        let d = BtDriver::new(air60(), Some(full));
        let caps = d.caps();
        assert!(caps.notice.as_deref().is_some_and(|n| n.contains("USB-C")));
        // 設定できるものは何も宣言しない (UI は「一般」タブだけを出す)。
        assert_eq!(
            caps,
            Capabilities {
                battery: true,
                notice: caps.notice.clone(),
                ..Capabilities::empty()
            }
        );
        assert_eq!(d.info().battery, Some(full));
        let st = d.read().unwrap();
        assert!(st.settings.is_empty() && st.keyboard.is_none() && st.lighting.is_empty());
        assert!(matches!(
            d.apply(&Change::Profile(0)),
            Err(HubError::Unsupported(_))
        ));
    }

    #[test]
    fn os_power_source_gives_level_and_charging() {
        // pmset -g accps / IOPowerSources で実機が返した形 (Air60 V2、Bluetooth LE)。
        let ps = PowerSource {
            name: "NuPhy Air60 V2 Bluetooth \u{3000} ".into(),
            current: Some(66),
            max: Some(100),
            is_charging: None,
            state: Some("Battery Power".into()),
        };
        assert_eq!(
            battery_of(&[ps.to_battery()], air60()),
            Some(Battery {
                percent: Some(66),
                charging: false
            })
        );
        // 外部電源 (充電中の印が無い版) → 充電中として出す。印があればそちらを信じる。
        let ac = PowerSource {
            state: Some("AC Power".into()),
            ..ps.clone()
        };
        assert!(ac.to_battery().charging);
        let full = PowerSource {
            is_charging: Some(false),
            ..ac.clone()
        };
        assert!(!full.to_battery().charging);
        // 残量が無い・壊れている → 不明 (機器は残る)。
        let unknown = PowerSource {
            current: None,
            ..ps.clone()
        };
        assert_eq!(unknown.to_battery().percent, None);
        let odd = PowerSource {
            current: Some(-66),
            ..ps.clone()
        };
        assert_eq!(odd.to_battery().percent, None);
        // Max が 100 以外でも % にする。
        let scaled = PowerSource {
            current: Some(3),
            max: Some(4),
            ..ps
        };
        assert_eq!(scaled.to_battery().percent, Some(75));
    }

    #[test]
    fn a_known_level_wins_and_skips_the_slow_source() {
        let at = |p: Option<u8>| {
            Some(Battery {
                percent: p,
                charging: false,
            })
        };
        // 速い出どころに残量があれば、遅いほう (system_profiler) は呼ばない。
        let got = prefer_known(at(Some(66)), || panic!("呼ばない"));
        assert_eq!(got, at(Some(66)));
        // 速いほうが不明 → 遅いほうの残量。
        assert_eq!(prefer_known(at(None), || at(Some(100))), at(Some(100)));
        assert_eq!(prefer_known(None, || at(Some(100))), at(Some(100)));
        // どちらも不明なら「不明」、どちらにも居なければ None。
        assert_eq!(prefer_known(at(None), || None), at(None));
        assert_eq!(prefer_known(None, || at(None)), at(None));
        assert_eq!(prefer_known(None, || None), None);
    }

    #[test]
    fn connected_keyboard_reports_its_level() {
        let list = parse_system_profiler(FIXTURE).unwrap();
        assert_eq!(
            battery_of(&list, air60()),
            Some(Battery {
                percent: Some(100),
                charging: false
            })
        );
    }

    #[test]
    fn connected_keyboard_without_a_level_is_unknown_not_dropped() {
        let json = FIXTURE.replace("\"device_batteryLevelMain\" : \"100%\",", "");
        assert_ne!(json, FIXTURE, "見本から残量の行を消せていない");
        let list = parse_system_profiler(&json).unwrap();
        assert_eq!(
            battery_of(&list, air60()),
            Some(Battery {
                percent: None,
                charging: false
            })
        );
    }

    #[test]
    fn devices_that_are_not_connected_are_ignored() {
        let list = parse_system_profiler(FIXTURE).unwrap();
        assert!(list.iter().all(|b| b.name != "Example Mouse"));
        // NuPhy が未接続側にしか居なければ、電池は返さない。
        let json = r#"{"SPBluetoothDataType": [{"device_not_connected": [
            {"NuPhy Air60 V2 Bluetooth  ": {"device_batteryLevelMain": "80%"}}
        ]}]}"#;
        let list = parse_system_profiler(json).unwrap();
        assert!(list.is_empty());
        assert_eq!(battery_of(&list, air60()), None);
    }

    #[test]
    fn other_connected_devices_do_not_match_the_keyboard() {
        let list = parse_system_profiler(FIXTURE).unwrap();
        // 一覧には接続中の 2 台が両方載る (照合は battery_of の仕事)。
        assert_eq!(list.len(), 2);
        let headset = list.iter().find(|b| b.name == "Example Headset").unwrap();
        assert_eq!(headset.percent, None);
        assert!(registry::match_bt(&headset.name).is_none());
        // NuPhy が居なければ、別の機器の値を拾わない。
        let others: Vec<BtBattery> = list
            .into_iter()
            .filter(|b| b.name == "Example Headset")
            .collect();
        assert_eq!(battery_of(&others, air60()), None);
    }

    #[test]
    fn name_with_the_ideographic_space_is_kept_raw_and_still_matches() {
        let list = parse_system_profiler(FIXTURE).unwrap();
        let nuphy = list
            .iter()
            .find(|b| b.name.starts_with("NuPhy"))
            .expect("NuPhy");
        assert_eq!(nuphy.name, "NuPhy Air60 V2 Bluetooth \u{3000} ");
        assert_eq!(
            registry::match_bt(&nuphy.name).map(|m| m.model),
            Some(air60().model)
        );
    }

    #[test]
    fn odd_levels_and_shapes_do_not_panic() {
        assert_eq!(parse_percent("85%"), Some(85));
        assert_eq!(parse_percent(" 7 % "), Some(7));
        assert_eq!(parse_percent("101%"), None);
        assert_eq!(parse_percent("n/a"), None);
        assert!(parse_system_profiler("not json").is_err());
        assert_eq!(parse_system_profiler("{}").unwrap(), vec![]);
        assert_eq!(
            parse_system_profiler(r#"{"SPBluetoothDataType": [{}]}"#).unwrap(),
            vec![]
        );
    }
}
