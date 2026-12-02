//! Bluetooth の電池専用機の確認 (読み取りのみ、macOS)。
//!
//! `cargo run -p devhub-hid --example btbattery`
//!
//! アプリと同じ経路 (`RealHub::scan` → `driver()` → `battery()`) で、一覧に出る Bluetooth の
//! 機器と電池残量を表示する。残量の出どころ 2 つ (IOPowerSources と system_profiler) の値も
//! 並べる。比べるときは `pmset -g accps` と `system_profiler SPBluetoothDataType` を見る。
//! デバイスには何も送らない。

use devhub_core::model::{Battery, Transport};
use devhub_hid::bluetooth;

fn pct(b: Option<Battery>) -> String {
    match b {
        None => "一覧に居ない".into(),
        Some(Battery {
            percent: Some(p),
            charging,
        }) => format!("{p}%{}", if charging { " 充電中" } else { "" }),
        Some(Battery { percent: None, .. }) => "接続中・残量不明".into(),
    }
}

fn main() {
    let hub = devhub_hid::connect().expect("hidapi を開けません");
    let list = hub.scan().expect("scan");
    let bt: Vec<_> = list
        .iter()
        .filter(|d| d.transport == Transport::Bluetooth)
        .collect();
    println!("scan: {} 台 (うち Bluetooth {} 台)", list.len(), bt.len());
    for d in bt {
        println!(
            "{} ({}) id={} transport={:?} driver={:?} supported={}",
            d.name, d.vendor, d.id, d.transport, d.driver, d.supported
        );
        let drv = match hub.driver(&d.id) {
            Ok(drv) => drv,
            Err(e) => {
                println!("  driver() 失敗: {e}");
                continue;
            }
        };
        let caps = drv.caps();
        println!("  caps.battery={}", caps.battery);
        println!("  開いた時点の電池: {}", pct(drv.info().battery));
        match drv.battery() {
            Ok(b) => println!("  battery(): {}", pct(Some(b))),
            Err(e) => println!("  battery(): {e}"),
        }
        if let Some(m) = bluetooth::model_of(&d.id) {
            let os = bluetooth::battery_of(&bluetooth::power_sources(), m);
            println!("  出どころ IOPowerSources: {}", pct(os));
            match bluetooth::system_profiler() {
                Ok(l) => println!(
                    "  出どころ system_profiler: {}",
                    pct(bluetooth::battery_of(&l, m))
                ),
                Err(e) => println!("  出どころ system_profiler: {e}"),
            }
        }
        if let Some(n) = &caps.notice {
            println!("  案内: {n}");
        }
    }
}
