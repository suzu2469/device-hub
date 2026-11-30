//! トレイの電池アイコンを確かめる。
//!
//! ```text
//! cargo run -p device-hub --example traybattery -- sheet out.png   # 4 サイズ × 明暗 × 状態の見本を PNG に
//! cargo run -p device-hub --example traybattery -- tray 20          # 実際のトレイに見本を 20 秒出す
//! ```

use device_hub::battery_icon::{self, BatteryTip};

fn samples() -> Vec<BatteryTip> {
    let t = |key: &str, percent, charging, asleep| BatteryTip {
        key: format!("sample:{key}"),
        name: format!("見本 {key}"),
        percent,
        charging,
        asleep,
    };
    vec![
        t("5", 5, false, false),
        t("15", 15, false, false),
        t("47", 47, false, false),
        t("82", 82, false, false),
        t("100", 100, false, false),
        t("63c", 63, true, false),
        t("82z", 82, false, true),
    ]
}

/// HICON を Windows 自身に `bg` の上へ描かせて (`DrawIconEx`、トレイと同じ合成)、画素を読む。
#[cfg(windows)]
fn draw_icon(icon: isize, size: usize, bg: [u8; 3]) -> Vec<[u8; 3]> {
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL};
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = size as i32;
        bmi.bmiHeader.biHeight = -(size as i32);
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        let old = SelectObject(dc, bmp as _);
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, size * size * 4);
        for p in px.chunks_exact_mut(4) {
            p.copy_from_slice(&[bg[2], bg[1], bg[0], 0]);
        }
        DrawIconEx(dc, 0, 0, icon as _, size as i32, size as i32, 0, std::ptr::null_mut(), DI_NORMAL);
        GdiFlush();
        let out = px.chunks_exact(4).map(|p| [p[2], p[1], p[0]]).collect();
        SelectObject(dc, old);
        DeleteObject(bmp as _);
        DeleteDC(dc);
        out
    }
}

#[cfg(windows)]
fn sheet(out: &str) {
    const ZOOM: usize = 6;
    const SIZES: [usize; 4] = [16, 20, 24, 32];
    let tips = samples();
    let cell = 32 * ZOOM + 8;
    let (w, h) = (cell * tips.len(), cell * SIZES.len() * 2);
    let mut img = image::RgbaImage::new(w as u32, h as u32);
    for (band, light) in [false, true].into_iter().enumerate() {
        // Windows 11 のタスクバーに近い背景。
        let bg: [u8; 3] = if light { [0xEE, 0xEE, 0xEE] } else { [0x1C, 0x1C, 0x1C] };
        for (row, &size) in SIZES.iter().enumerate() {
            for (col, tip) in tips.iter().enumerate() {
                let look = battery_icon::look(tip, light);
                let mask = battery_icon::render_mask(size, &look.text)
                    .unwrap_or_else(|| panic!("{size}px に {} が描けない", look.text));
                let bgra = battery_icon::colorize(&mask, &look);
                let icon = battery_icon::icon_from_bgra(size, &bgra).expect("HICON を作れない");
                let drawn = draw_icon(icon, size, bg);
                battery_icon::destroy(icon);
                let (ox, oy) = (col * cell + 4, (band * SIZES.len() + row) * cell + 4);
                for y in 0..32 * ZOOM {
                    for x in 0..32 * ZOOM {
                        let (sx, sy) = (x / ZOOM, y / ZOOM);
                        let mut px = bg;
                        if sx < size && sy < size {
                            px = drawn[sy * size + sx];
                        } else if (sx == size || sy == size) && sx <= size && sy <= size {
                            px = [0x80, 0x80, 0x80]; // アイコンの枠
                        }
                        img.put_pixel(
                            (ox + x) as u32,
                            (oy + y) as u32,
                            image::Rgba([px[0], px[1], px[2], 255]),
                        );
                    }
                }
            }
        }
    }
    img.save(out).expect("PNG を保存できない");
    println!("{out}: 列 = {:?}", tips.iter().map(|t| t.label()).collect::<Vec<_>>());
    println!("行 = 暗いタスクバー {SIZES:?} px、明るいタスクバー {SIZES:?} px");
}

#[cfg(windows)]
fn tray(secs: u64) {
    use windows_sys::Win32::UI::Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER};
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    device_hub::resident::start_tray();
    println!("tray_active = {}", device_hub::resident::tray_active());
    let tips = samples();
    device_hub::resident::set_battery_icons(&tips);
    let class: Vec<u16> = "DeviceHubTray\0".encode_utf16().collect();
    let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    for t in &tips {
        let mut id: NOTIFYICONIDENTIFIER = unsafe { std::mem::zeroed() };
        id.cbSize = std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32;
        id.hWnd = hwnd;
        id.uID = battery_icon::uid_of(&t.key);
        let mut r = unsafe { std::mem::zeroed() };
        let hr = unsafe { Shell_NotifyIconGetRect(&id, &mut r) };
        println!(
            "{:<24} uid={:#010x} hr={hr:#x} rect=({}, {})-({}, {})",
            t.label(),
            id.uID,
            r.left,
            r.top,
            r.right,
            r.bottom
        );
    }
    std::thread::sleep(std::time::Duration::from_secs(secs));
    device_hub::resident::remove_tray();
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["sheet", out] => sheet(out),
        ["tray", secs] => tray(secs.parse().expect("秒数")),
        _ => eprintln!("使い方: traybattery sheet <out.png> | tray <秒>"),
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Windows 専用");
}
