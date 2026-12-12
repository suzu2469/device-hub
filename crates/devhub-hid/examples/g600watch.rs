//! Logicool G600 (046d:c24a) の状態監視 — 読み取りのみ (GET_FEATURE だけ送る)。
//!
//! 0xF0 (ホストモード・プロファイル・DPI スロット)、0xF1 (いまの点灯)、0xF2 を 250 ms おきに読み、
//! 値が変わったときだけ時刻 (UTC) つきで表示する。だれがいつホストモードに入れるかを調べる用
//! (docs/PROTOCOL_NOTES.md §7.6)。
//!
//! **G HUB やアプリでプロファイルを書いているあいだは動かさない** — 書き込み直後の GET は
//! プロファイルを壊す (§7.4)。
//!
//! ```bash
//! cargo run -p devhub-hid --example g600watch -- [秒数 (既定 60)]
//! ```
use std::time::{Duration, Instant};

fn main() {
    let secs: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);
    let api = hidapi::HidApi::new().unwrap();
    let Some(info) = api
        .device_list()
        .find(|d| d.vendor_id() == 0x046d && d.product_id() == 0xc24a && d.usage_page() == 0xff80)
    else {
        println!("G600 (FF80) が見つかりません");
        return;
    };
    let dev = match info.open_device(&api) {
        Ok(d) => d,
        Err(e) => {
            println!("open failed: {e}");
            return;
        }
    };
    let start = Instant::now();
    let mut last: Vec<Option<Vec<u8>>> = vec![None; 3];
    while start.elapsed() < Duration::from_secs(secs) {
        for (i, (id, len)) in [(0xF0u8, 4usize), (0xF1, 8), (0xF2, 5)]
            .into_iter()
            .enumerate()
        {
            let mut buf = vec![0u8; len];
            buf[0] = id;
            let now = match dev.get_feature_report(&mut buf) {
                Ok(n) => buf[..n].to_vec(),
                Err(e) => {
                    println!(
                        "{:>7.1}s report {id:#04x}: {e}",
                        start.elapsed().as_secs_f32()
                    );
                    continue;
                }
            };
            if last[i].as_ref() != Some(&now) {
                let hex: Vec<String> = now.iter().map(|b| format!("{b:02x}")).collect();
                println!(
                    "{:>7.1}s {} {}",
                    start.elapsed().as_secs_f32(),
                    utc_now(),
                    hex.join(" ")
                );
                last[i] = Some(now);
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// 壁時計 (UTC の時:分:秒)。外部クレートなしで出す。
fn utc_now() -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{:02}:{:02}:{:02}Z", t / 3600 % 24, t / 60 % 60, t % 60)
}
