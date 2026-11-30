//! タスクバーの電池残量を確かめる。
//!
//! ```text
//! cargo run -p device-hub --example taskbarbattery -- sheet out.png   # 見本 (明暗 × 倍率) を PNG に
//! cargo run -p device-hub --example taskbarbattery -- show 20          # 実際のタスクバーに見本を 20 秒出す
//! ```

use device_hub::taskbar_battery::{self, BatteryTip};
use devhub_core::model::DeviceKind;

fn samples() -> Vec<BatteryTip> {
    let t = |kind, percent, charging, asleep| BatteryTip {
        name: "見本".into(),
        kind,
        percent,
        charging,
        asleep,
    };
    vec![
        t(DeviceKind::Mouse, 82, false, false),
        t(DeviceKind::Keyboard, 15, false, false),
        t(DeviceKind::Mouse, 63, true, false),
        t(DeviceKind::Mouse, 8, false, false),
        t(DeviceKind::Mouse, 45, false, true),
    ]
}

#[cfg(windows)]
fn sheet(out: &str) {
    const SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];
    let tips = samples();
    let mut rows = vec![];
    for light in [false, true] {
        let cells: Vec<_> = tips.iter().map(|t| taskbar_battery::cell(t, light)).collect();
        // Windows 11 のタスクバーに近い背景。
        let bg: [u8; 3] = if light { [0xEE, 0xEE, 0xEE] } else { [0x1C, 0x1C, 0x1C] };
        for s in SCALES {
            let h = (48.0 * s).round() as i32;
            let (w, px) = taskbar_battery::render(&cells, h, s).expect("描けない");
            rows.push((w as u32, h as u32, px, bg));
        }
    }
    let width = rows.iter().map(|r| r.0).max().unwrap() + 16;
    let height = rows.iter().map(|r| r.1 + 8).sum::<u32>() + 8;
    let mut img = image::RgbaImage::from_pixel(width, height, image::Rgba([0x80, 0x80, 0x80, 255]));
    let mut y0 = 8;
    for (w, h, px, bg) in &rows {
        for y in 0..*h {
            for x in 0..width - 16 {
                let mut c = [bg[0], bg[1], bg[2]];
                if x < *w {
                    // 乗算済み BGRA を背景に重ねる。
                    let p = &px[((y * w + x) * 4) as usize..][..4];
                    let a = p[3] as u32;
                    for (ch, s) in c.iter_mut().zip([p[2], p[1], p[0]]) {
                        *ch = (s as u32 + *ch as u32 * (255 - a) / 255).min(255) as u8;
                    }
                }
                img.put_pixel(x + 8, y0 + y, image::Rgba([c[0], c[1], c[2], 255]));
            }
        }
        y0 += h + 8;
    }
    img.save(out).expect("PNG を保存できない");
    println!("{out}: 列 = {:?}", tips.iter().map(|t| t.label()).collect::<Vec<_>>());
    println!("行 = 暗いタスクバー ×{SCALES:?}、明るいタスクバー ×{SCALES:?}");
}

#[cfg(windows)]
fn show(secs: u64) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, FindWindowW, GetWindowRect, IsWindowVisible,
    };
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let strip = || unsafe {
        let tb = FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null());
        FindWindowExW(tb, std::ptr::null_mut(), wide(taskbar_battery::CLASS).as_ptr(), std::ptr::null())
    };
    device_hub::resident::start_tray();
    println!("tray_active = {}", device_hub::resident::tray_active());
    device_hub::resident::set_taskbar_batteries(samples());
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let h = strip();
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetWindowRect(h, &mut r) };
    println!(
        "帯: hwnd={h:?} visible={} rect=({}, {})-({}, {})",
        unsafe { IsWindowVisible(h) },
        r.left,
        r.top,
        r.right,
        r.bottom
    );
    std::thread::sleep(std::time::Duration::from_secs(secs));
    device_hub::resident::remove_tray();
    std::thread::sleep(std::time::Duration::from_millis(300));
    println!("終了後: 帯の窓 = {:?} (null なら消えた)", strip());
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["sheet", out] => sheet(out),
        ["show", secs] => show(secs.parse().expect("秒数")),
        _ => eprintln!("使い方: taskbarbattery sheet <out.png> | show <秒>"),
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Windows 専用");
}
