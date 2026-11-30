//! Logicool HID++ 2.0 の生プローブ (読み取りのみ)。
//!
//! FF00/02 (long report 0x11) を開き、ping → 機能表 → 名前 / FW / 電池 /
//! DPI / レポートレート / オンボードプロファイル記述を表示する。
//!
//! ```bash
//! cargo run -p devhub-hid --example hidppprobe            # 046d の全 FF00/02
//! cargo run -p devhub-hid --example hidppprobe -- c539 1  # PID と device index を指定
//! ```
use std::time::{Duration, Instant};

const SW: u8 = 0x0D;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let want_pid = args.get(1).and_then(|s| u16::from_str_radix(s, 16).ok());
    let want_idx = args.get(2).and_then(|s| s.parse::<u8>().ok());
    let api = hidapi::HidApi::new().unwrap();
    for d in api.device_list() {
        if d.vendor_id() != 0x046d || d.usage_page() != 0xff00 || d.usage() != 0x02 {
            continue;
        }
        if want_pid.is_some_and(|p| p != d.product_id()) {
            continue;
        }
        println!(
            "== {:04x}:{:04x} {:?} path={:?}",
            d.vendor_id(),
            d.product_id(),
            d.product_string(),
            d.path()
        );
        let dev = match d.open_device(&api) {
            Ok(x) => x,
            Err(e) => {
                println!("  open failed: {e}");
                continue;
            }
        };
        let idxs: Vec<u8> = match want_idx {
            Some(i) => vec![i],
            None => vec![0xff, 1, 2],
        };
        for idx in idxs {
            probe(&dev, idx);
        }
    }
}

fn req(dev: &hidapi::HidDevice, idx: u8, feat: u8, func: u8, params: &[u8]) -> Result<Vec<u8>, String> {
    let mut buf = [0u8; 20];
    buf[0] = 0x11;
    buf[1] = idx;
    buf[2] = feat;
    buf[3] = (func << 4) | SW;
    buf[4..4 + params.len()].copy_from_slice(params);
    dev.write(&buf).map_err(|e| format!("write: {e}"))?;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(600) {
        let mut r = [0u8; 32];
        let n = dev.read_timeout(&mut r, 100).map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            continue;
        }
        let r = r[..n].to_vec();
        if r.len() < 4 || r[1] != idx {
            println!("    (other) {}", hex(&r));
            continue;
        }
        if r[2] == 0xff && r[3] == feat && r[4] == buf[3] {
            return Err(format!("hidpp20 error {:#04x}", r[5]));
        }
        if r[2] == 0x8f {
            return Err(format!("hidpp10 error {:#04x}", r[5]));
        }
        if r[2] == feat && r[3] == buf[3] {
            return Ok(r[4..].to_vec());
        }
        println!("    (notif) {}", hex(&r));
    }
    Err("timeout".into())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

fn feat_name(id: u16) -> &'static str {
    match id {
        0x0000 => "Root",
        0x0001 => "FeatureSet",
        0x0002 => "FeatureInfo",
        0x0003 => "DeviceFwVersion",
        0x0004 => "DeviceUnitId",
        0x0005 => "DeviceName",
        0x0007 => "DeviceFriendlyName",
        0x0008 => "KeepAlive",
        0x00C2 => "DfuControlSigned",
        0x00D0 => "DFU",
        0x1000 => "BatteryStatus",
        0x1001 => "BatteryVoltage",
        0x1004 => "UnifiedBattery",
        0x1300 => "LedControl",
        0x1802 => "DeviceReset",
        0x1803 => "GpioAccess",
        0x1805 => "OobState",
        0x1806 => "ConfigurableDeviceProperties",
        0x1811 => "Unknown1811",
        0x1814 => "ChangeHost",
        0x1815 => "HostsInfo",
        0x18A1 => "LedSwControl?",
        0x1B04 => "ReprogControlsV4",
        0x1D4B => "WirelessDeviceStatus",
        0x1DF3 => "EquadDJDebugInfo",
        0x1E00 => "EnableHiddenFeatures",
        0x1E02 => "ManageDeactivatableFeatures",
        0x1EB0 => "TdeAccessToNvm",
        0x1F1F => "FirmwareProperties",
        0x1F20 => "AdcMeasurement",
        0x2110 => "SmartShift",
        0x2121 => "HiResWheel",
        0x2150 => "Thumbwheel",
        0x2201 => "AdjustableDpi",
        0x2202 => "ExtendedAdjustableDpi",
        0x2205 => "PointerMotionScaling",
        0x2250 => "AnalysisMode",
        0x8010 => "Gkey",
        0x8020 => "Mkeys",
        0x8030 => "MR",
        0x8040 => "BrightnessControl",
        0x8060 => "ReportRate",
        0x8061 => "ExtendedAdjustableReportRate",
        0x8070 => "ColorLedEffects",
        0x8071 => "RgbEffects",
        0x8080 => "PerKeyLighting",
        0x8081 => "PerKeyLightingV2",
        0x8090 => "ModeStatus",
        0x8100 => "OnboardProfiles",
        0x8110 => "MouseButtonSpy",
        0x8111 => "LatencyMonitoring",
        0x8120 => "GamingAttachments",
        0x8123 => "ForceFeedback",
        _ => "?",
    }
}

fn probe(dev: &hidapi::HidDevice, idx: u8) {
    println!("-- device index {idx:#04x}");
    // Root.ping (fn1) → protocol major/minor
    match req(dev, idx, 0x00, 1, &[0, 0, 0x5A]) {
        Ok(r) => println!("  ping: protocol {}.{} echo={:#04x}", r[0], r[1], r[2]),
        Err(e) => {
            println!("  ping: {e}");
            return;
        }
    }
    // Root.getFeature(FeatureSet)
    let fs = match req(dev, idx, 0x00, 0, &[0x00, 0x01]) {
        Ok(r) => r[0],
        Err(e) => {
            println!("  getFeature(0001): {e}");
            return;
        }
    };
    let count = req(dev, idx, fs, 0, &[]).map(|r| r[0]).unwrap_or(0);
    println!("  features: {count} (+root)");
    let mut feats: Vec<(u8, u16, u8, u8)> = vec![(0, 0, 0, 0)];
    for i in 1..=count {
        match req(dev, idx, fs, 1, &[i]) {
            Ok(r) => {
                let id = u16::from_be_bytes([r[0], r[1]]);
                feats.push((i, id, r[2], r[3]));
                println!(
                    "    [{i:2}] {id:04x} {:<28} type={:#04x} ver={}",
                    feat_name(id),
                    r[2],
                    r[3]
                );
            }
            Err(e) => println!("    [{i:2}] {e}"),
        }
    }
    let find = |id: u16| feats.iter().find(|f| f.1 == id).map(|f| f.0);

    if let Some(f) = find(0x0005) {
        let n = req(dev, idx, f, 0, &[]).map(|r| r[0]).unwrap_or(0);
        let mut name = Vec::new();
        while (name.len() as u8) < n {
            match req(dev, idx, f, 1, &[name.len() as u8]) {
                Ok(r) => name.extend(r.iter().take((n as usize - name.len()).min(16))),
                Err(e) => {
                    println!("  name: {e}");
                    break;
                }
            }
        }
        let ty = req(dev, idx, f, 2, &[]).map(|r| r[0]);
        println!("  name: {:?} type={ty:?}", String::from_utf8_lossy(&name));
    }
    if let Some(f) = find(0x0003) {
        let n = req(dev, idx, f, 0, &[]).map(|r| r[0]).unwrap_or(0);
        for e in 0..n {
            if let Ok(r) = req(dev, idx, f, 1, &[e]) {
                println!(
                    "  fw[{e}]: type={} {}{:02x}.{:02x} build {:04x} raw={}",
                    r[0],
                    String::from_utf8_lossy(&r[1..4]),
                    r[4],
                    r[5],
                    u16::from_be_bytes([r[6], r[7]]),
                    hex(&r[..16])
                );
            }
        }
    }
    for (id, func) in [(0x1000u16, 0u8), (0x1001, 0), (0x1004, 1)] {
        if let Some(f) = find(id) {
            println!("  battery {id:04x}: {:?}", req(dev, idx, f, func, &[]).map(|r| hex(&r[..8])));
        }
    }
    if let Some(f) = find(0x2201) {
        println!("  dpi sensors: {:?}", req(dev, idx, f, 0, &[]).map(|r| r[0]));
        println!("  dpi list: {:?}", req(dev, idx, f, 1, &[0]).map(|r| hex(&r)));
        println!("  dpi now: {:?}", req(dev, idx, f, 2, &[0]).map(|r| hex(&r[..8])));
    }
    if let Some(f) = find(0x8060) {
        println!("  rate list: {:?}", req(dev, idx, f, 0, &[]).map(|r| hex(&r[..4])));
        println!("  rate now: {:?}", req(dev, idx, f, 1, &[]).map(|r| hex(&r[..4])));
    }
    if let Some(f) = find(0x8061) {
        println!("  xrate caps: {:?}", req(dev, idx, f, 0, &[]).map(|r| hex(&r[..8])));
        println!("  xrate list: {:?}", req(dev, idx, f, 1, &[]).map(|r| hex(&r[..8])));
        println!("  xrate now: {:?}", req(dev, idx, f, 2, &[]).map(|r| hex(&r[..8])));
    }
    if let Some(f) = find(0x8070) {
        // getInfo → [zone_count, nv_caps BE, ext_caps BE]、getZoneInfo(z) → [index, location BE, 効果数, …]
        let info = req(dev, idx, f, 0, &[]);
        println!("  led info: {:?}", info.as_ref().map(|r| hex(&r[..5])));
        let zones = info.map(|r| r[0]).unwrap_or(0);
        for z in 0..zones {
            println!("  led zone {z}: {:?}", req(dev, idx, f, 1, &[z]).map(|r| hex(&r[..6])));
        }
    }
    if let Some(f) = find(0x8100) {
        let desc = req(dev, idx, f, 0, &[]);
        println!("  profiles desc: {:?}", desc.as_ref().map(|r| hex(r)));
        println!("  onboard mode: {:?}", req(dev, idx, f, 2, &[]).map(|r| hex(&r[..4])));
        println!("  current profile: {:?}", req(dev, idx, f, 4, &[]).map(|r| hex(&r[..4])));
        println!("  current dpi idx: {:?}", req(dev, idx, f, 0xB, &[]).map(|r| hex(&r[..4])));
        // DEVHUB_DUMP=0001,0101 でセクタ全体 (255B) を 16B 単位で読む
        // (最後の 1 片はセクタ末尾から 16B 前にずらして範囲外エラーを避ける)。
        if let Ok(list) = std::env::var("DEVHUB_DUMP") {
            let size = desc
                .as_ref()
                .map(|r| u16::from_be_bytes([r[7], r[8]]))
                .unwrap_or(255);
            for s in list.split(',') {
                let Ok(sector) = u16::from_str_radix(s.trim(), 16) else {
                    continue;
                };
                let mut data = vec![0u8; size as usize];
                let mut off = 0u16;
                while off < size {
                    let at = off.min(size - 16);
                    let p = [(sector >> 8) as u8, sector as u8, (at >> 8) as u8, at as u8];
                    match req(dev, idx, f, 5, &p) {
                        Ok(r) => data[at as usize..at as usize + 16].copy_from_slice(&r[..16]),
                        Err(e) => println!("  dump {sector:04x}+{at}: {e}"),
                    }
                    off += 16;
                }
                println!("  sector {sector:04x}:");
                for (i, c) in data.chunks(16).enumerate() {
                    println!("    {:03x}: {}", i * 16, hex(c));
                }
            }
        }
        // ディレクトリ (user sector 0x0000 / ROM 0x0100) を先頭 32B だけ読む
        for sector in [0x0000u16, 0x0100] {
            for off in [0u16, 16] {
                let p = [
                    (sector >> 8) as u8,
                    sector as u8,
                    (off >> 8) as u8,
                    off as u8,
                ];
                println!(
                    "  mem {sector:04x}+{off:02x}: {:?}",
                    req(dev, idx, f, 5, &p).map(|r| hex(&r))
                );
            }
        }
    }
}
