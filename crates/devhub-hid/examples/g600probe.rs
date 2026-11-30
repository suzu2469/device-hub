//! Logicool G600 (046d:c24a) の生プローブ — 読み取りのみ (GET_FEATURE だけ送る)。
//!
//! FF80:80 コレクションの feature report 0xF0 (現在のプロファイル/DPI) と
//! 0xF3–0xF5 (プロファイル 3 枚、154 B) を読んで表示する。
//!
//! ```bash
//! cargo run -p devhub-hid --example g600probe
//! ```
fn main() {
    let api = hidapi::HidApi::new().unwrap();
    let Some(info) = api
        .device_list()
        .find(|d| d.vendor_id() == 0x046d && d.product_id() == 0xc24a && d.usage_page() == 0xff80)
    else {
        println!("G600 (FF80) が見つかりません");
        return;
    };
    println!("path={:?} usage={:#04x}", info.path(), info.usage());
    let dev = match info.open_device(&api) {
        Ok(d) => d,
        Err(e) => {
            println!("open failed: {e}");
            return;
        }
    };
    for (id, len) in [(0xF0u8, 4usize), (0xF3, 154), (0xF4, 154), (0xF5, 154)] {
        let mut buf = vec![0u8; len];
        buf[0] = id;
        match dev.get_feature_report(&mut buf) {
            Ok(n) => {
                println!("== report {id:#04x} ({n} B)");
                for (i, c) in buf[..n].chunks(16).enumerate() {
                    let hex: Vec<String> = c.iter().map(|b| format!("{b:02x}")).collect();
                    println!("  {:03x}: {}", i * 16, hex.join(" "));
                }
            }
            Err(e) => println!("== report {id:#04x}: {e}"),
        }
    }
}
