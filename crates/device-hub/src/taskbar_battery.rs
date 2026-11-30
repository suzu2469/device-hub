//! タスクバーの電池残量 — 電池つきの機器ごとに「機器の記号 + 残量」を、
//! タスクバーの通知領域 (トレイ) の左隣に描く。
//!
//! Windows 11 にはタスクバーへ部品を足す公式の仕組みが無い (ツールバー / DeskBand は廃止)。
//! そこで TrafficMonitor などと同じく、タスクバーの窓 (`Shell_TrayWnd`) に透過の子ウィンドウを差し込む。
//! - 子ウィンドウの `WS_EX_LAYERED` は、マニフェストで Windows 8 以降の互換を宣言していることが前提
//!   (gpui の manifest が Windows 10/11 を宣言済み)。
//! - 他プロセスの窓の子にすると入力キューがエクスプローラーとつながるので、窓はトレイスレッド
//!   (メッセージを回すだけで止まらない) が持つ。UI スレッドは中身を渡して知らせるだけ
//!   (`resident::set_taskbar_batteries`)。
//! - `sync` は冪等: タスクバーが作り直されていれば窓を作り直し、絵と位置は変わったときだけ更新する。
//!
//! 数字の色の段階はサイドバー (`ui::battery_pill`) と同じ `battery_level`。

use devhub_core::model::DeviceKind;

/// 残量の段階 (サイドバーとタスクバーで共通)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatteryLevel {
    Charging,
    /// 10% 以下。
    Critical,
    /// 20% 以下。
    Low,
    Normal,
}

pub fn battery_level(pct: u8, charging: bool) -> BatteryLevel {
    if charging {
        BatteryLevel::Charging
    } else if pct <= 10 {
        BatteryLevel::Critical
    } else if pct <= 20 {
        BatteryLevel::Low
    } else {
        BatteryLevel::Normal
    }
}

/// 電池つきの機器 1 台分 (UI → タスクバー / トレイのツールチップ)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryTip {
    pub name: String,
    pub kind: DeviceKind,
    pub percent: u8,
    pub charging: bool,
    /// 無線がスリープ中 (残量は最後に読めた値)。
    pub asleep: bool,
}

impl BatteryTip {
    /// ツールチップの 1 行 (`PRO WIRELESS 82%` など)。
    pub fn label(&self) -> String {
        let state = if self.charging {
            " 充電中"
        } else if self.asleep {
            " (スリープ中)"
        } else {
            ""
        };
        format!("{} {}%{state}", self.name, self.percent)
    }
}

/// タスクバーに描く 1 台分: 機器の記号 (Segoe Fluent Icons) と残量。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub glyph: char,
    pub text: String,
    pub rgb: [u8; 3],
    /// 全体の不透明度 (スリープ中は薄くする)。
    pub alpha: u8,
}

/// 機器の種類 → Segoe Fluent Icons / MDL2 Assets の記号。
pub fn glyph_of(kind: DeviceKind) -> char {
    match kind {
        DeviceKind::Mouse => '\u{E962}',
        DeviceKind::Keyboard => '\u{E765}',
        DeviceKind::Other => '\u{E772}',
    }
}

/// `tip` を、明るいタスクバー (`light`) かどうかに合わせて描くときの中身。
pub fn cell(tip: &BatteryTip, light: bool) -> Cell {
    use BatteryLevel::*;
    let rgb = match (battery_level(tip.percent, tip.charging), light) {
        (Normal, false) => [0xFF, 0xFF, 0xFF],
        (Normal, true) => [0x1B, 0x1B, 0x1B],
        (Low, false) => [0xFF, 0xB0, 0x3B],
        (Low, true) => [0xB3, 0x5C, 0x00],
        (Critical, false) => [0xFF, 0x5F, 0x57],
        (Critical, true) => [0xC4, 0x2B, 0x1C],
        (Charging, false) => [0x6C, 0xCB, 0x5F],
        (Charging, true) => [0x10, 0x7C, 0x10],
    };
    Cell {
        glyph: glyph_of(tip.kind),
        text: format!("{}%", tip.percent),
        rgb,
        alpha: if tip.asleep && !tip.charging { 0x80 } else { 0xFF },
    }
}

/// 帯を置く x (タスクバーの左端から)。トレイの左に `gap` 空けて置き、
/// アプリのボタン (`apps_right` まで) にかぶるなら置かない。
pub fn place_x(tray_left: i32, apps_right: i32, width: i32, gap: i32) -> Option<i32> {
    let x = tray_left - gap - width;
    (x >= apps_right + gap).then_some(x)
}

/// 文字の濃さ `cov` (幅 `w`) を、列の範囲 `spans` = `(x0, x1, cell)` ごとの色で塗った
/// 乗算済み BGRA (`UpdateLayeredWindow` の形)。字の無いところも不透明度 1 にして、
/// 帯のどこをクリックしても拾えるようにする。
pub fn colorize(cov: &[u8], w: usize, spans: &[(usize, usize, &Cell)]) -> Vec<u8> {
    cov.iter()
        .enumerate()
        .flat_map(|(i, &c)| {
            let x = i % w;
            let (rgb, alpha) = spans
                .iter()
                .find(|(x0, x1, _)| (*x0..*x1).contains(&x))
                .map_or(([0; 3], 0), |(_, _, cl)| (cl.rgb, cl.alpha));
            let a = ((c as u16 * alpha as u16) / 255) as u8;
            let m = |v: u8| ((v as u16 * a as u16) / 255) as u8;
            [m(rgb[2]), m(rgb[1]), m(rgb[0]), a.max(1)]
        })
        .collect()
}

// ==================================================================== Windows

#[cfg(windows)]
mod win {
    use super::Cell;
    use std::cell::RefCell;
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, GdiFlush,
        GetTextExtentPoint32W, GetTextFaceW, SelectObject, SetBkMode, SetTextColor, TextOutW,
        AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, HBITMAP, HDC, HFONT,
        OUT_TT_PRECIS, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, FindWindowW, GetWindow,
        GetWindowRect, IsWindow, IsWindowVisible, LoadCursorW, RegisterClassW, SetWindowPos,
        ShowWindow, UpdateLayeredWindow, GW_HWNDPREV, HWND_TOP, IDC_ARROW, MA_NOACTIVATE,
        SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, ULW_ALPHA, WM_LBUTTONUP, WM_MOUSEACTIVATE,
        WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    /// 帯の窓クラス名 (検証用 example が探すのに使う)。
    pub const CLASS: &str = "DeviceHubTaskbarBattery";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// タスクバーが明るい色か (設定 → 個人用設定 → 色 → 「Windows モード」)。
    pub fn light_taskbar() -> bool {
        let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let name = wide("SystemUsesLightTheme");
        let mut v = 0u32;
        let mut len = 4u32;
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                &mut v as *mut u32 as *mut c_void,
                &mut len,
            )
        };
        rc == 0 && v != 0
    }

    /// 32bpp・上から下の DIB を作る。返り値は (ビットマップ, 画素)。
    unsafe fn dib(dc: HDC, w: i32, h: i32) -> Option<(HBITMAP, *mut u8)> {
        let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..unsafe { std::mem::zeroed() }
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp =
            unsafe { CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0) };
        (!bmp.is_null() && !bits.is_null()).then_some((bmp, bits as *mut u8))
    }

    /// `faces` を順に試し、実際にその書体になった最初のフォント (無ければ最後の候補)。
    unsafe fn font(dc: HDC, faces: &[&str], px: i32, weight: i32) -> HFONT {
        let mut last: HFONT = std::ptr::null_mut();
        for face in faces {
            if !last.is_null() {
                unsafe { DeleteObject(last) };
            }
            let w = wide(face);
            last = unsafe {
                CreateFontW(
                    -px,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as _,
                    OUT_TT_PRECIS as _,
                    CLIP_DEFAULT_PRECIS as _,
                    ANTIALIASED_QUALITY as _,
                    0,
                    w.as_ptr(),
                )
            };
            let prev = unsafe { SelectObject(dc, last) };
            let mut got = [0u16; 64];
            let n = unsafe { GetTextFaceW(dc, got.len() as i32, got.as_mut_ptr()) };
            unsafe { SelectObject(dc, prev) };
            if n > 0 && String::from_utf16_lossy(&got[..n as usize - 1]) == *face {
                break;
            }
        }
        last
    }

    unsafe fn extent(dc: HDC, f: HFONT, s: &[u16]) -> SIZE {
        let mut sz = SIZE { cx: 0, cy: 0 };
        unsafe {
            let prev = SelectObject(dc, f);
            GetTextExtentPoint32W(dc, s.as_ptr(), s.len() as i32, &mut sz);
            SelectObject(dc, prev);
        }
        sz
    }

    /// 帯の絵: (幅, 乗算済み BGRA)。高さは `height`、文字の大きさは `scale` 倍 (DPI / 96)。
    pub fn render(cells: &[Cell], height: i32, scale: f32) -> Option<(i32, Vec<u8>)> {
        let px = |v: f32| (v * scale).round() as i32;
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let gf = font(dc, &["Segoe Fluent Icons", "Segoe MDL2 Assets"], px(18.), 400);
            let tf = font(dc, &["Segoe UI Variable Text", "Segoe UI"], px(15.), 600);
            let (pad, inner, between) = (px(4.), px(4.), px(12.));
            // 測ってから並べる: (グリフ x, 文字 x, 終わり x, グリフ, 文字, 高さ)。
            let mut runs = vec![];
            let mut x = pad;
            for c in cells {
                let g: Vec<u16> = c.glyph.to_string().encode_utf16().collect();
                let t: Vec<u16> = c.text.encode_utf16().collect();
                let (gs, ts) = (extent(dc, gf, &g), extent(dc, tf, &t));
                runs.push((x, x + gs.cx + inner, x + gs.cx + inner + ts.cx, g, t, gs.cy, ts.cy));
                x += gs.cx + inner + ts.cx + between;
            }
            let width = (x - between + pad).max(1);
            let out = dib(dc, width, height).map(|(bmp, bits)| {
                let old = SelectObject(dc, bmp);
                std::ptr::write_bytes(bits, 0, (width * height * 4) as usize);
                SetBkMode(dc, TRANSPARENT as _);
                SetTextColor(dc, 0x00FF_FFFF);
                for (gx, tx, _, g, t, gh, th) in &runs {
                    let prev = SelectObject(dc, gf);
                    TextOutW(dc, *gx, (height - gh) / 2, g.as_ptr(), g.len() as i32);
                    SelectObject(dc, tf);
                    TextOutW(dc, *tx, (height - th) / 2, t.as_ptr(), t.len() as i32);
                    SelectObject(dc, prev);
                }
                GdiFlush();
                // 白で描いたので、どのチャンネルも文字の濃さ (グレースケール AA)。
                let pxs = std::slice::from_raw_parts(bits, (width * height * 4) as usize);
                let cov: Vec<u8> = pxs.chunks_exact(4).map(|p| p[0].max(p[1]).max(p[2])).collect();
                SelectObject(dc, old);
                DeleteObject(bmp);
                let spans: Vec<(usize, usize, &Cell)> = runs
                    .iter()
                    .zip(cells)
                    .map(|((gx, _, end, ..), c)| (*gx as usize, *end as usize, c))
                    .collect();
                (width, super::colorize(&cov, width as usize, &spans))
            });
            DeleteObject(gf);
            DeleteObject(tf);
            DeleteDC(dc);
            out
        }
    }

    /// 乗算済み BGRA を層つき窓に載せる (窓の大きさも `w`×`h` になる)。
    fn present(hwnd: HWND, w: i32, h: i32, bgra: &[u8]) -> bool {
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return false;
            }
            let ok = dib(dc, w, h).is_some_and(|(bmp, bits)| {
                std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits, (w * h * 4) as usize);
                let old = SelectObject(dc, bmp);
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let size = SIZE { cx: w, cy: h };
                let src = POINT { x: 0, y: 0 };
                let r = UpdateLayeredWindow(
                    hwnd,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    &size,
                    dc,
                    &src,
                    0,
                    &blend,
                    ULW_ALPHA,
                );
                SelectObject(dc, old);
                DeleteObject(bmp);
                r != 0
            });
            DeleteDC(dc);
            ok
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_LBUTTONUP => {
                crate::resident::request_show();
                0
            }
            // タスクバー (エクスプローラー) の窓をアクティブにしない。
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
    }

    /// 出している帯。トレイスレッドだけが触る。
    struct Strip {
        hwnd: HWND,
        /// 差し込んだ先の `Shell_TrayWnd` (エクスプローラーが作り直すと変わる)。
        parent: HWND,
        /// いま描いてある中身・高さ・倍率と、そのときの幅。
        drawn: Option<(Vec<Cell>, i32, u32)>,
        w: i32,
        /// いま置いてある x (置いていなければ None)。
        x: Option<i32>,
    }

    thread_local! {
        static STRIP: RefCell<Option<Strip>> = const { RefCell::new(None) };
    }

    fn rect(h: HWND) -> RECT {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetWindowRect(h, &mut r) };
        r
    }

    fn create(parent: HWND) -> Option<HWND> {
        let class = wide(CLASS);
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(wndproc);
            wc.hInstance = hinst;
            wc.lpszClassName = class.as_ptr();
            wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
            RegisterClassW(&wc); // 2 回目以降は「登録済み」で失敗するが問題ない。
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                parent,
                std::ptr::null_mut(),
                hinst,
                std::ptr::null::<c_void>(),
            );
            (!hwnd.is_null()).then_some(hwnd)
        }
    }

    /// 帯を消す (トレイスレッドから)。
    pub fn close() {
        STRIP.with_borrow_mut(|s| {
            if let Some(s) = s.take() {
                if unsafe { IsWindow(s.hwnd) } != 0 {
                    unsafe { DestroyWindow(s.hwnd) };
                }
            }
        });
    }

    /// 帯を `cells` に合わせる (トレイスレッドから。何度呼んでも同じ結果になる)。
    pub fn sync(cells: &[Cell]) {
        if cells.is_empty() {
            return close();
        }
        let tb = unsafe { FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null()) };
        let find = |c: &str| unsafe {
            FindWindowExW(tb, std::ptr::null_mut(), wide(c).as_ptr(), std::ptr::null())
        };
        let (tray, apps) = (find("TrayNotifyWnd"), find("ReBarWindow32"));
        if tb.is_null() || tray.is_null() {
            return close();
        }
        let (rt, rn) = (rect(tb), rect(tray));
        let h = rt.bottom - rt.top;
        if rt.right - rt.left < h {
            return close(); // 縦置きのタスクバー (Windows 10) には出さない。
        }
        let apps_right = if apps.is_null() { rt.left } else { rect(apps).right };
        let dpi = unsafe { GetDpiForWindow(tb) }.max(96);
        STRIP.with_borrow_mut(|st| {
            // 窓が無い・壊れた・タスクバーが作り直された → 作り直す。
            let stale = st
                .as_ref()
                .is_none_or(|s| s.parent != tb || unsafe { IsWindow(s.hwnd) } == 0);
            if stale {
                if let Some(s) = st.take() {
                    if unsafe { IsWindow(s.hwnd) } != 0 {
                        unsafe { DestroyWindow(s.hwnd) };
                    }
                }
                let Some(hwnd) = create(tb) else {
                    return;
                };
                *st = Some(Strip {
                    hwnd,
                    parent: tb,
                    drawn: None,
                    w: 0,
                    x: None,
                });
            }
            let Some(s) = st.as_mut() else {
                return;
            };
            let want = (cells.to_vec(), h, dpi);
            if s.drawn.as_ref() != Some(&want) {
                let Some((w, bgra)) = render(cells, h, dpi as f32 / 96.0) else {
                    return;
                };
                if !present(s.hwnd, w, h, &bgra) {
                    return;
                }
                s.w = w;
                s.drawn = Some(want);
                s.x = None; // 幅が変わったので置き直す。
            }
            let gap = (8 * dpi / 96) as i32;
            match super::place_x(rn.left - rt.left, apps_right - rt.left, s.w, gap) {
                Some(x) => {
                    let covered = !unsafe { GetWindow(s.hwnd, GW_HWNDPREV) }.is_null();
                    let hidden = unsafe { IsWindowVisible(s.hwnd) } == 0;
                    if s.x != Some(x) || covered || hidden {
                        unsafe {
                            SetWindowPos(
                                s.hwnd,
                                HWND_TOP,
                                x,
                                0,
                                s.w,
                                h,
                                SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            )
                        };
                        s.x = Some(x);
                    }
                }
                None => {
                    if s.x.take().is_some() {
                        unsafe { ShowWindow(s.hwnd, SW_HIDE) };
                    }
                }
            }
        });
    }
}

#[cfg(windows)]
pub use win::{close, light_taskbar, render, sync, CLASS};

#[cfg(not(windows))]
pub fn light_taskbar() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tip(percent: u8, charging: bool) -> BatteryTip {
        BatteryTip {
            name: "PRO WIRELESS".into(),
            kind: DeviceKind::Mouse,
            percent,
            charging,
            asleep: false,
        }
    }

    #[test]
    fn levels_match_the_sidebar_thresholds() {
        use BatteryLevel::*;
        let got: Vec<_> = [(5, false), (10, false), (11, false), (20, false), (21, false), (5, true)]
            .iter()
            .map(|&(p, c)| battery_level(p, c))
            .collect();
        assert_eq!(got, vec![Critical, Critical, Low, Low, Normal, Charging]);
    }

    #[test]
    fn cell_follows_kind_level_taskbar_and_sleep() {
        let t = tip(82, false);
        assert_eq!(cell(&t, false).rgb, [0xFF; 3], "暗いタスクバーは白");
        assert_eq!(cell(&t, true).rgb, [0x1B; 3], "明るいタスクバーは黒");
        assert_eq!(cell(&t, false).text, "82%");
        assert_eq!(cell(&t, false).glyph, '\u{E962}', "マウスの記号");
        let kb = BatteryTip { kind: DeviceKind::Keyboard, ..t.clone() };
        assert_ne!(cell(&kb, false).glyph, cell(&t, false).glyph);
        assert_ne!(cell(&tip(15, false), false).rgb, cell(&t, false).rgb);
        let asleep = BatteryTip { asleep: true, ..t.clone() };
        assert_eq!(cell(&asleep, false).alpha, 0x80);
        assert_eq!(cell(&t, false).alpha, 0xFF);
    }

    #[test]
    fn labels_say_charging_and_sleep() {
        assert_eq!(tip(82, false).label(), "PRO WIRELESS 82%");
        assert_eq!(tip(82, true).label(), "PRO WIRELESS 82% 充電中");
        let asleep = BatteryTip { asleep: true, ..tip(82, false) };
        assert_eq!(asleep.label(), "PRO WIRELESS 82% (スリープ中)");
    }

    #[test]
    fn strip_sits_left_of_the_tray_unless_it_would_cover_app_buttons() {
        // 実機 (3440 幅・中央寄せ): アプリのボタン 1410..1898、トレイ 3167〜。
        assert_eq!(place_x(3167, 1898, 110, 8), Some(3049));
        // アプリのボタンが右まで伸びてきたら置かない。
        assert_eq!(place_x(3167, 3100, 110, 8), None);
        assert_eq!(place_x(3167, 3167 - 8 - 110 - 8, 110, 8), Some(3049), "ちょうど収まる");
    }

    #[test]
    fn colorize_premultiplies_each_span_and_keeps_gaps_clickable() {
        let red = Cell { glyph: ' ', text: String::new(), rgb: [200, 0, 0], alpha: 0xFF };
        let dim = Cell { glyph: ' ', text: String::new(), rgb: [0, 0, 200], alpha: 0x80 };
        // 幅 3 × 1 行: x=0 は赤の範囲、x=1 は範囲外、x=2 は薄い青の範囲。
        let px = colorize(&[255, 255, 255], 3, &[(0, 1, &red), (2, 3, &dim)]);
        assert_eq!(&px[0..4], &[0, 0, 200, 255], "BGRA・乗算済み");
        assert_eq!(&px[4..8], &[0, 0, 0, 1], "範囲外は透明 (クリックは拾う)");
        assert_eq!(&px[8..12], &[100, 0, 0, 128], "薄い範囲は色も半分");
    }
}
