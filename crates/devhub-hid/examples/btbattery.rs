//! Bluetooth の電池専用機の確認 (読み取りのみ、macOS)。
//!
//! `cargo run -p devhub-hid --example btbattery`
//!
//! アプリと同じ経路 (`RealHub::scan` → `driver()` → `battery()`) で、一覧に出る Bluetooth の
//! 機器と電池残量を表示する。比べるときは `system_profiler SPBluetoothDataType` の
//! `Battery Level` を見る。デバイスには何も送らない。

use devhub_core::model::Transport;

fn main() {
    let hub = devhub_hid::connect().expect("hidapi を開けません");
    let list = hub.scan().expect("scan");
    let bt: Vec<_> = list
        .iter()
        .filter(|d| d.transport == Transport::Bluetooth)
        .collect();
    println!("scan: {} 台 (うち Bluetooth {} 台)", list.len(), bt.len());
    for d in bt {
        let drv = match hub.driver(&d.id) {
            Ok(drv) => drv,
            Err(e) => {
                println!("{} id={} driver() 失敗: {e}", d.name, d.id);
                continue;
            }
        };
        let caps = drv.caps();
        let pct = |b: Option<devhub_core::model::Battery>| match b.and_then(|b| b.percent) {
            Some(p) => format!("{p}%"),
            None => "不明".into(),
        };
        println!(
            "{} ({}) id={} transport={:?} driver={:?} supported={} caps.battery={}",
            d.name, d.vendor, d.id, d.transport, d.driver, d.supported, caps.battery
        );
        println!("  開いた時点の電池: {}", pct(drv.info().battery));
        match drv.battery() {
            Ok(b) => println!("  battery(): {} (充電中={})", pct(Some(b)), b.charging),
            Err(e) => println!("  battery(): {e}"),
        }
        if let Some(n) = &caps.notice {
            println!("  案内: {n}");
        }
    }
}
