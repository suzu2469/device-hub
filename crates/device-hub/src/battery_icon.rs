//! タスクトレイの電池アイコン — 電池を持つデバイス 1 台につき 1 個、残量の数字を描いたアイコンを出す。
//!
//! - UI ティックが `BatteryTip` の一覧を作り、`resident::set_battery_icons` に渡す。
//! - `plan` が「いま出ているアイコン」との差分 (追加・更新・削除) を作る。絵が変わったときだけ描き直す。
//! - 絵は GDI で数字を白黒に描き、文字の濃さをアルファにしてタスクバーの明暗に合う色で塗る (`render_mask`)。
//!
//! 数字の色の段階はサイドバー (`ui::battery_pill`) と同じ `battery_level` を使う。

use std::collections::BTreeMap;

/// 残量の段階 (サイドバーとトレイで共通)。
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

/// トレイに出す電池 1 台分 (UI → トレイ)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryTip {
    /// デバイス ID。アイコンの番号 (`uid_of`) の元なので、実行をまたいで同じ値にする。
    pub key: String,
    pub name: String,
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

/// アイコンの絵。これが変わったときだけ描き直す。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub text: String,
    pub rgb: [u8; 3],
    /// 全体の不透明度 (スリープ中は薄くする)。
    pub alpha: u8,
}

/// `tip` を、明るいタスクバー (`light`) かどうかに合わせて描くときの絵。
pub fn look(tip: &BatteryTip, light: bool) -> Look {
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
    Look {
        text: tip.percent.to_string(),
        rgb,
        alpha: if tip.asleep && !tip.charging { 0x80 } else { 0xFF },
    }
}

/// トレイアイコンの番号 (NOTIFYICONDATA の uID)。デバイス ID の FNV-1a。
/// 1 はアプリ本体のアイコンなので、最上位ビットを立てて重ならないようにする。
pub fn uid_of(key: &str) -> u32 {
    let h = key
        .bytes()
        .fold(0x811C_9DC5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    0x8000_0000 | h
}

/// いま出ているアイコン 1 個。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub look: Look,
    pub tip: String,
    /// Windows の HICON (テストでは 0)。
    pub icon: isize,
}

/// `plan` が出す操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Add { uid: u32, look: Look, tip: String },
    /// `look` は絵が変わったときだけ `Some` (描き直す)。
    Update { uid: u32, look: Option<Look>, tip: String },
    Remove(u32),
}

/// 出ているアイコン `shown` を `want` に合わせるための操作。変化が無ければ空。
pub fn plan(shown: &BTreeMap<u32, Shown>, want: &[BatteryTip], light: bool) -> Vec<Op> {
    let mut ops = vec![];
    let mut keep = vec![];
    for t in want {
        let uid = uid_of(&t.key);
        keep.push(uid);
        let (lk, tip) = (look(t, light), t.label());
        match shown.get(&uid) {
            None => ops.push(Op::Add { uid, look: lk, tip }),
            Some(s) if s.look != lk || s.tip != tip => ops.push(Op::Update {
                uid,
                look: (s.look != lk).then_some(lk),
                tip,
            }),
            Some(_) => {}
        }
    }
    ops.extend(
        shown
            .keys()
            .filter(|u| !keep.contains(u))
            .map(|&u| Op::Remove(u)),
    );
    ops
}

/// 文字の濃さ `cov` (`w`×`h`、0..=255) の、インクがある範囲 `(x0, y0, x1, y1)` (x1/y1 は含まない)。
pub fn ink_bbox(cov: &[u8], w: usize, h: usize) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if cov[y * w + x] != 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    (x1 > x0).then_some((x0, y0, x1, y1))
}

/// `cov` (`w` 幅) の `bbox` の範囲を、`size`×`size` の中央に置いた濃さを返す。
/// 範囲が `size` に収まらない、または下書きの端に触れている (切れている) なら None。
pub fn place(
    cov: &[u8],
    w: usize,
    h: usize,
    bbox: (usize, usize, usize, usize),
    size: usize,
) -> Option<Vec<u8>> {
    let (x0, y0, x1, y1) = bbox;
    let (bw, bh) = (x1 - x0, y1 - y0);
    if bw > size || bh > size || x0 == 0 || y0 == 0 || x1 == w || y1 == h {
        return None;
    }
    let (ox, oy) = ((size - bw) / 2, (size - bh) / 2);
    let mut out = vec![0u8; size * size];
    for y in 0..bh {
        for x in 0..bw {
            out[(oy + y) * size + ox + x] = cov[(y0 + y) * w + x0 + x];
        }
    }
    Some(out)
}

/// 濃さ → BGRA (ストレートアルファ。アイコンの 32bpp ビットマップの形)。
pub fn colorize(mask: &[u8], look: &Look) -> Vec<u8> {
    let [r, g, b] = look.rgb;
    mask.iter()
        .flat_map(|&c| [b, g, r, ((c as u16 * look.alpha as u16) / 255) as u8])
        .collect()
}

// ==================================================================== Windows (GDI)

#[cfg(windows)]
mod gdi {
    use std::ffi::c_void;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
        GdiFlush, SelectObject, SetBkMode, SetTextColor, TextOutW, ANTIALIASED_QUALITY,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
        DIB_RGB_COLORS, FW_BOLD, HBITMAP, HDC, OUT_TT_PRECIS, TRANSPARENT,
    };
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, ICONINFO};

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

    /// 32bpp・上から下の DIB を作って `dc` に選ぶ。返り値は (ビットマップ, 画素)。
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

    /// `text` を `size`×`size` いっぱいに収まる最大の太字で描いた濃さ (中央寄せ)。
    pub fn render_mask(size: usize, text: &str) -> Option<Vec<u8>> {
        // 下書きは十分広くとり、インクが端に触れたら (切れたら) 収まっていない扱いにする。
        let (w, h) = (size * 6, size * 4);
        let txt: Vec<u16> = text.encode_utf16().collect();
        let face = wide("Segoe UI");
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let Some((bmp, bits)) = dib(dc, w as i32, h as i32) else {
                DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, bmp);
            SetBkMode(dc, TRANSPARENT as _);
            SetTextColor(dc, 0x00FF_FFFF);
            let mut found = None;
            for em in (6..=size * 2).rev() {
                std::ptr::write_bytes(bits, 0, w * h * 4);
                let font = CreateFontW(
                    -(em as i32),
                    0,
                    0,
                    0,
                    FW_BOLD as _,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as _,
                    OUT_TT_PRECIS as _,
                    CLIP_DEFAULT_PRECIS as _,
                    ANTIALIASED_QUALITY as _,
                    0,
                    face.as_ptr(),
                );
                let prev = SelectObject(dc, font as _);
                TextOutW(dc, size as i32, 0, txt.as_ptr(), txt.len() as i32);
                GdiFlush();
                SelectObject(dc, prev);
                DeleteObject(font as _);
                // 白で描いたので、どのチャンネルも文字の濃さ (グレースケール AA)。
                let px = std::slice::from_raw_parts(bits, w * h * 4);
                let cov: Vec<u8> = px.chunks_exact(4).map(|p| p[0].max(p[1]).max(p[2])).collect();
                if let Some(m) =
                    super::ink_bbox(&cov, w, h).and_then(|b| super::place(&cov, w, h, b, size))
                {
                    found = Some(m);
                    break;
                }
            }
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
            found
        }
    }

    /// BGRA (`size`×`size`、ストレートアルファ) から HICON を作る。使い終わったら `destroy`。
    pub fn icon_from_bgra(size: usize, bgra: &[u8]) -> Option<isize> {
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let made = dib(dc, size as i32, size as i32);
            DeleteDC(dc);
            let (color, bits) = made?;
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits, size * size * 4);
            // AND マスクは全部 0 (32bpp のアルファが使われる)。行は 16 bit 境界。
            let zeros = vec![0u8; size.div_ceil(16) * 2 * size];
            let mask = CreateBitmap(size as i32, size as i32, 1, 1, zeros.as_ptr() as *const c_void);
            let info = ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            };
            let icon = CreateIconIndirect(&info);
            DeleteObject(mask);
            DeleteObject(color);
            (!icon.is_null()).then_some(icon as isize)
        }
    }

    pub fn destroy(icon: isize) {
        if icon != 0 {
            unsafe { DestroyIcon(icon as _) };
        }
    }
}

#[cfg(windows)]
pub use gdi::{destroy, icon_from_bgra, light_taskbar, render_mask};

#[cfg(test)]
mod tests {
    use super::*;

    fn tip(key: &str, percent: u8, charging: bool) -> BatteryTip {
        BatteryTip {
            key: key.into(),
            name: "PRO WIRELESS".into(),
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
    fn look_follows_level_taskbar_and_sleep() {
        let t = tip("a", 82, false);
        assert_eq!(look(&t, false).rgb, [0xFF; 3], "暗いタスクバーは白");
        assert_eq!(look(&t, true).rgb, [0x1B; 3], "明るいタスクバーは黒");
        assert_eq!(look(&t, false).text, "82");
        assert_ne!(look(&tip("a", 15, false), false).rgb, look(&t, false).rgb);
        let asleep = BatteryTip { asleep: true, ..t.clone() };
        assert_eq!(look(&asleep, false).alpha, 0x80);
        assert_eq!(look(&t, false).alpha, 0xFF);
    }

    #[test]
    fn labels_say_charging_and_sleep() {
        assert_eq!(tip("a", 82, false).label(), "PRO WIRELESS 82%");
        assert_eq!(tip("a", 82, true).label(), "PRO WIRELESS 82% 充電中");
        let asleep = BatteryTip { asleep: true, ..tip("a", 82, false) };
        assert_eq!(asleep.label(), "PRO WIRELESS 82% (スリープ中)");
    }

    #[test]
    fn uids_are_stable_and_never_the_app_icon() {
        let a = uid_of("hid:046d:c539:1234");
        assert_eq!(a, uid_of("hid:046d:c539:1234"));
        assert_ne!(a, uid_of("hid:046d:c539:5678"));
        assert_ne!(a, 1);
        assert!(a & 0x8000_0000 != 0);
    }

    fn shown_from(ops: &[Op]) -> BTreeMap<u32, Shown> {
        let mut m = BTreeMap::new();
        for op in ops {
            if let Op::Add { uid, look, tip } = op {
                m.insert(*uid, Shown { look: look.clone(), tip: tip.clone(), icon: 0 });
            }
        }
        m
    }

    #[test]
    fn plan_adds_then_does_nothing_until_something_changes() {
        let want = vec![tip("a", 82, false), tip("b", 40, false)];
        let ops = plan(&BTreeMap::new(), &want, false);
        assert_eq!(ops.len(), 2);
        assert!(ops.iter().all(|o| matches!(o, Op::Add { .. })));
        let shown = shown_from(&ops);
        assert!(plan(&shown, &want, false).is_empty(), "変化なしなら何もしない");

        // 残量が変わった → 描き直し。
        let ops = plan(&shown, &[tip("a", 81, false), tip("b", 40, false)], false);
        let a = uid_of("a");
        assert!(matches!(&ops[..], [Op::Update { uid, look: Some(l), .. }] if *uid == a && l.text == "81"));
        // タスクバーが明るくなった → 両方描き直し。
        let ops = plan(&shown, &want, true);
        assert_eq!(ops.len(), 2);
        assert!(ops.iter().all(|o| matches!(o, Op::Update { look: Some(_), .. })));
        // 1 台いなくなった → 削除。
        assert_eq!(plan(&shown, &want[..1], false), vec![Op::Remove(uid_of("b"))]);
    }

    #[test]
    fn plan_retips_without_redrawing_when_only_the_label_changes() {
        let want = vec![tip("a", 82, false)];
        let shown = shown_from(&plan(&BTreeMap::new(), &want, false));
        let renamed = BatteryTip { name: "G PRO".into(), ..want[0].clone() };
        let ops = plan(&shown, &[renamed], false);
        assert!(matches!(&ops[..], [Op::Update { look: None, tip, .. }] if tip == "G PRO 82%"));
    }

    #[test]
    fn place_centers_the_ink_and_rejects_clipped_or_oversized_text() {
        // 10x8 の下書きの (3,2)-(6,5) に 3x3 のインク。
        let (w, h) = (10, 8);
        let mut cov = vec![0u8; w * h];
        for y in 2..5 {
            for x in 3..6 {
                cov[y * w + x] = 200;
            }
        }
        let bb = ink_bbox(&cov, w, h).unwrap();
        assert_eq!(bb, (3, 2, 6, 5));
        let m = place(&cov, w, h, bb, 5).unwrap();
        // 5x5 の中央 (1..4) に入る。
        let lit: Vec<usize> = (0..25).filter(|&i| m[i] != 0).collect();
        assert_eq!(lit, vec![6, 7, 8, 11, 12, 13, 16, 17, 18]);
        assert!(place(&cov, w, h, bb, 2).is_none(), "大きすぎる");
        assert!(place(&cov, w, h, (0, 2, 3, 5), 5).is_none(), "左端で切れている");
        assert!(ink_bbox(&[0; 4], 2, 2).is_none());
    }

    #[test]
    fn colorize_uses_coverage_times_alpha_as_straight_alpha() {
        let l = Look { text: String::new(), rgb: [10, 20, 30], alpha: 0x80 };
        assert_eq!(colorize(&[255, 0], &l), vec![30, 20, 10, 0x80, 30, 20, 10, 0]);
    }
}
