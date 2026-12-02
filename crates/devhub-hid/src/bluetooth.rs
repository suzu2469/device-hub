//! Bluetooth 接続で設定用 IF を出さない機種 (`DriverKind::BtBattery`)。
//!
//! 設定はできないので、OS が知っている電池残量だけを返す。macOS では
//! `system_profiler SPBluetoothDataType -json` の `device_connected` に
//! `device_batteryLevelMain` (`"100%"`) が載る (IORegistry には載らない — 実機で確認)。
//! 接続中でも残量の行が無いことがあるので、そのときは「不明」として扱い、デバイスは一覧に残す。
//! 機種は registry の `BT_MODELS` で製品名から引く。

use devhub_core::backend::*;
use devhub_core::model::*;
use devhub_core::registry::{self, BtModel};

/// system_profiler が報告する、接続中の Bluetooth 機器 1 台分。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BtBattery {
    /// 機器名 (OS の表示のまま。前後の空白も落とさない)。
    pub name: String,
    /// 0..=100。報告が無ければ None。
    pub percent: Option<u8>,
}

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

/// 接続中の一覧のうち、機種 `m` に当たる機器の電池。一覧に居なければ None (OS が接続を知らない)。
/// 居るが残量の報告が無いときは `percent: None` (不明)。充電中かは OS が報告しないので常に false。
pub fn battery_of(list: &[BtBattery], m: &BtModel) -> Option<Battery> {
    list.iter()
        .find(|b| registry::match_bt(&b.name).is_some_and(|x| x.model == m.model))
        .map(|b| Battery {
            percent: b.percent,
            charging: false,
        })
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
