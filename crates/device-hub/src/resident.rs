//! 常駐 (常時起動) — G HUB と同じく「閉じても裏で動き続ける」ための部品。
//! 参考: narurea/device-hub, karupoka47/device-hub, fujisha/device-hub, syarukasu/device-hub。
//!
//! - **スタートアップ登録**: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` に
//!   `"<exe>" --background` を書く (管理者権限不要・ユーザー単位)。
//!   macOS は `~/Library/LaunchAgents/<AGENT_ID>.plist` (RunAtLoad) で同じことをする。
//! - **タスクトレイ**: 専用スレッドに隠しウィンドウ + `Shell_NotifyIconW`。
//!   左クリック/ダブルクリックで窓を開き、右クリックでメニュー (開く / 終了)。
//!   エクスプローラー再起動 (`TaskbarCreated`) でアイコンを付け直す。
//! - **閉じても常駐**: 窓の × は `on_window_should_close` で横取りして隠すだけ。
//!   デバイスのワーカー・プロセス監視 (自動プロファイル)・電池ポーリングは動き続ける。
//!
//! GPUI 側とはアトミック変数でやり取りする (トレイスレッドは GPUI に触らない)。
//! UI のティックが `take_request()` を拾って窓を出す/終了する。
//!
//! macOS はトレイの代わりにメニューバー (`NSStatusItem`) に出す。電池残量はアイコンの横に
//! 文字で並べ、クリックで開くメニューに 1 台ずつと 開く / 終了 を置く。
//! それ以外の OS では何もしない (ビルドだけ通す)。

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// トレイからの依頼。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// 窓を表示して前面へ。
    Show,
    /// アプリを終了。
    Quit,
}

static REQUEST: AtomicU8 = AtomicU8::new(0);
static TRAY_UP: AtomicBool = AtomicBool::new(false);
static CLOSE_TO_TRAY: AtomicBool = AtomicBool::new(true);

/// コマンドライン引数。スタートアップ登録はこれを付けて起動する。
pub const BACKGROUND_ARG: &str = "--background";

/// `--background` 付きで起動されたか (ログイン時の自動起動)。
pub fn started_in_background() -> bool {
    std::env::args().any(|a| a == BACKGROUND_ARG)
}

/// UI ティックから呼ぶ: 溜まっている依頼を 1 件取り出す。
pub fn take_request() -> Option<Request> {
    match REQUEST.swap(0, Ordering::AcqRel) {
        1 => Some(Request::Show),
        2 => Some(Request::Quit),
        _ => None,
    }
}

/// 依頼を置く (トレイのメニュー・2 つ目の起動・macOS の再オープンから)。UI ティックが拾う。
pub fn post(r: Request) {
    let v = match r {
        Request::Show => 1,
        Request::Quit => 2,
    };
    // Quit は Show で上書きしない。
    if r == Request::Show && REQUEST.load(Ordering::Acquire) == 2 {
        return;
    }
    REQUEST.store(v, Ordering::Release);
}

/// トレイ / メニューバーに出す電池 1 台分 (caps.battery があり、残量が読めたデバイス)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryReading {
    pub name: String,
    pub percent: u8,
    pub charging: bool,
}

/// 1 台分の表示 (`"HTS Plus Pro 87%"` / `"HTS Plus Pro 87% 充電中"`)。
fn reading_label(r: &BatteryReading) -> String {
    format!(
        "{} {}{}",
        r.name,
        r.percent,
        if r.charging { "% 充電中" } else { "%" }
    )
}

/// トレイのツールチップ (`"Device HUB · HTS Plus Pro 87% · SU66 Max 40% 充電中"`)。
pub fn tooltip(readings: &[BatteryReading]) -> String {
    if readings.is_empty() {
        return "Device HUB".into();
    }
    let parts: Vec<String> = readings.iter().map(reading_label).collect();
    format!("Device HUB · {}", parts.join(" · "))
}

/// メニューバーの短い表示 (`"87% · ⚡︎40%"`)。電池を報告するデバイスが無ければ空。
pub fn menu_title(readings: &[BatteryReading]) -> String {
    let parts: Vec<String> = readings
        .iter()
        .map(|r| format!("{}{}%", if r.charging { BOLT } else { "" }, r.percent))
        .collect();
    parts.join(" · ")
}

/// 充電中の印。U+FE0E で絵文字ではなく文字 (メニューバーの文字色) として描かせる。
const BOLT: &str = "\u{26A1}\u{FE0E}";

/// トレイアイコンが出ているか (出ていないのに隠すと戻せないので、隠す前に確認する)。
pub fn tray_active() -> bool {
    TRAY_UP.load(Ordering::Acquire)
}

/// × で閉じたときに常駐するか (prefs から反映)。
pub fn set_close_to_tray(on: bool) {
    CLOSE_TO_TRAY.store(on, Ordering::Release);
}

/// × を押されたとき: 常駐するなら true (呼び出し側は窓を隠して閉じない)。
pub fn should_hide_on_close() -> bool {
    CLOSE_TO_TRAY.load(Ordering::Acquire) && tray_active()
}

// ==================================================================== Windows 実装

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
    };
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, FindWindowW,
        DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, IsIconic, IsWindowVisible,
        LoadIconW, LoadImageW, PostMessageW, RegisterClassW, RegisterWindowMessageW,
        SetForegroundWindow, ShowWindow, TrackPopupMenu, TranslateMessage, IDI_APPLICATION,
        IMAGE_ICON, LR_DEFAULTCOLOR, MF_SEPARATOR, MF_STRING, MSG, SM_CXSMICON, SM_CYSMICON,
        SW_HIDE, SW_RESTORE, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CONTEXTMENU,
        WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    };

    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const VALUE: &str = "DeviceHub";
    const WM_TRAY: u32 = WM_APP + 1;
    const ID_OPEN: usize = 1;
    const ID_QUIT: usize = 2;

    static TASKBAR_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn command_line() -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        Some(format!("\"{}\" {}", exe.display(), BACKGROUND_ARG))
    }

    pub fn single_instance() -> bool {
        let name = wide(r"Local\DeviceHub.SingleInstance");
        let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if h.is_null() {
            return true;
        }
        if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            return true;
        }
        unsafe { CloseHandle(h) };
        let class = wide("DeviceHubTray");
        let tray = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
        if !tray.is_null() {
            unsafe { PostMessageW(tray, WM_TRAY, 0, WM_LBUTTONUP as isize) };
        } else {
            let title = wide("Device HUB");
            let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
            if !hwnd.is_null() {
                unsafe {
                    ShowWindow(hwnd, SW_RESTORE);
                    SetForegroundWindow(hwnd);
                }
            }
        }
        false
    }

    pub fn set_status(readings: &[BatteryReading]) {
        set_tooltip(&tooltip(readings));
    }

    fn set_tooltip(text: &str) {
        let class = wide("DeviceHubTray");
        let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
        if hwnd.is_null() {
            return;
        }
        let mut nid = tray_data(hwnd);
        nid.uFlags = NIF_TIP;
        let tip = wide(text);
        let n = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }

    fn open_run(access: u32) -> Option<HKEY> {
        let mut key: HKEY = std::ptr::null_mut();
        let path = wide(RUN_KEY);
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, access, &mut key) };
        (rc == 0).then_some(key)
    }

    pub fn autostart_enabled() -> bool {
        let Some(key) = open_run(KEY_QUERY_VALUE) else {
            return false;
        };
        let name = wide(VALUE);
        let mut buf = vec![0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let mut ty = 0u32;
        let rc = unsafe {
            RegQueryValueExW(
                key,
                name.as_ptr(),
                std::ptr::null(),
                &mut ty,
                buf.as_mut_ptr() as *mut u8,
                &mut len,
            )
        };
        unsafe { RegCloseKey(key) };
        if rc != 0 || ty != REG_SZ {
            return false;
        }
        // 別の場所の exe を指していたら「無効」扱い (移動後に設定し直させる)。
        let v = String::from_utf16_lossy(&buf[..(len as usize / 2)]);
        let v = v.trim_end_matches('\0');
        command_line().is_some_and(|c| v.eq_ignore_ascii_case(&c))
    }

    pub fn set_autostart(on: bool) -> Result<(), String> {
        let key = open_run(KEY_SET_VALUE).ok_or("レジストリ (Run) を開けません")?;
        let name = wide(VALUE);
        let rc = if on {
            let cmd = command_line().ok_or("実行ファイルの場所が分かりません")?;
            let data = wide(&cmd);
            unsafe {
                RegSetValueExW(
                    key,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr() as *const u8,
                    (data.len() * 2) as u32,
                )
            }
        } else {
            let rc = unsafe { RegDeleteValueW(key, name.as_ptr()) };
            // 2 = ERROR_FILE_NOT_FOUND (元から無い) は成功扱い。
            if rc == 2 {
                0
            } else {
                rc
            }
        };
        unsafe { RegCloseKey(key) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!("レジストリへの書き込みに失敗しました (code {rc})"))
        }
    }

    fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid
    }

    fn add_icon(hwnd: HWND) -> bool {
        let mut nid = tray_data(hwnd);
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        unsafe {
            // exe に埋め込んだアイコン (リソース ID 1、build.rs)。無ければ既定の絵。
            let hinst = GetModuleHandleW(std::ptr::null());
            let icon = LoadImageW(
                hinst,
                // MAKEINTRESOURCE(1): ポインタではなく整数 ID。
                std::ptr::without_provenance::<u16>(1),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR,
            );
            nid.hIcon = if icon.is_null() {
                LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
            } else {
                icon as _
            };
        }
        let tip = wide("Device HUB — 常駐中 (クリックで開く)");
        let n = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 }
    }

    fn show_menu(hwnd: HWND) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let open = wide("Device HUB を開く");
            let quit = wide("終了");
            AppendMenuW(menu, MF_STRING, ID_OPEN, open.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(menu, MF_STRING, ID_QUIT, quit.as_ptr());
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            // 前面にしておかないとメニュー外クリックで閉じない (MS KB135788)。
            SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                hwnd,
                std::ptr::null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            match cmd as usize {
                ID_OPEN => post(Request::Show),
                ID_QUIT => post(Request::Quit),
                _ => {}
            }
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_TRAY {
            match (lp & 0xFFFF) as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => post(Request::Show),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            return 0;
        }
        let tc = TASKBAR_CREATED.load(Ordering::Relaxed);
        if tc != 0 && msg == tc {
            // エクスプローラーが再起動した: アイコンを付け直す。
            TRAY_UP.store(add_icon(hwnd), Ordering::Release);
            return 0;
        }
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    pub fn start_tray() {
        if TRAY_UP.load(Ordering::Acquire) {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let spawned = std::thread::Builder::new()
            .name("devhub-tray".into())
            .spawn(move || unsafe {
                let class = wide("DeviceHubTray");
                let hinst = GetModuleHandleW(std::ptr::null());
                let mut wc: WNDCLASSW = std::mem::zeroed();
                wc.lpfnWndProc = Some(wndproc);
                wc.hInstance = hinst;
                wc.lpszClassName = class.as_ptr();
                RegisterClassW(&wc);
                let title = wide("Device HUB Tray");
                // 通常の (表示しない) トップレベル窓: TaskbarCreated のブロードキャストを受けるため
                // メッセージ専用窓 (HWND_MESSAGE) にはしない。
                let hwnd = CreateWindowExW(
                    0,
                    class.as_ptr(),
                    title.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    hinst,
                    std::ptr::null::<c_void>(),
                );
                if hwnd.is_null() {
                    let _ = tx.send(false);
                    return;
                }
                let tc = wide("TaskbarCreated");
                TASKBAR_CREATED.store(RegisterWindowMessageW(tc.as_ptr()), Ordering::Relaxed);
                let ok = add_icon(hwnd);
                TRAY_UP.store(ok, Ordering::Release);
                let _ = tx.send(ok);
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
                TRAY_UP.store(false, Ordering::Release);
            });
        if spawned.is_ok() {
            // アイコンが出るまで少しだけ待つ (起動直後に隠す判定に使うため)。
            let _ = rx.recv_timeout(std::time::Duration::from_millis(1500));
        }
    }

    /// 終了前にトレイアイコンを消す (残ると次にマウスを乗せるまで幽霊アイコンが残る)。
    pub fn remove_tray() {
        // トレイ窓は同じプロセス — プロセス終了で消えるが、明示的に消しておく。
        // (窓ハンドルはスレッド内なので、クラス名で探して NIM_DELETE する。)
        unsafe {
            let class = wide("DeviceHubTray");
            let hwnd = windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(
                class.as_ptr(),
                std::ptr::null(),
            );
            if !hwnd.is_null() {
                Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
            }
        }
        TRAY_UP.store(false, Ordering::Release);
    }

    pub fn hide_window(hwnd: isize) {
        if hwnd != 0 {
            unsafe { ShowWindow(hwnd as HWND, SW_HIDE) };
        }
    }

    /// 隠した窓を戻す (GPUI の activate_window と併用 — こちらは隠れている窓の表示だけ)。
    pub fn show_window(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let h = hwnd as HWND;
            if IsIconic(h) != 0 {
                ShowWindow(h, SW_RESTORE);
            } else {
                ShowWindow(h, SW_SHOW);
            }
            SetForegroundWindow(h);
        }
    }

    pub fn window_hidden(hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindowVisible(hwnd as HWND) == 0 }
    }
}

// ==================================================================== macOS 実装

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, Sel};
    use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSCellImagePosition, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
        NSVariableStatusItemLength,
    };
    use objc2_foundation::{
        NSDistributedNotificationCenter, NSNotificationSuspensionBehavior, NSString,
    };
    use std::cell::RefCell;

    /// 2 つ目の起動が、先に居るプロセスへ「窓を出して」と頼む分散通知。
    const SHOW_NOTIFICATION: &str = "com.devicehub.DeviceHub.show";

    /// メニューバーの絵 (SF Symbol の名前)。キーボードの絵にする。
    pub const TRAY_SYMBOL: &str = "keyboard";

    define_class!(
        // SAFETY: NSObject に継承の制約は無く、Drop も実装しない。
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "DeviceHubStatusMenuTarget"]
        struct MenuTarget;

        impl MenuTarget {
            #[unsafe(method(openHub:))]
            fn open_hub(&self, _sender: Option<&AnyObject>) {
                post(Request::Show);
            }

            #[unsafe(method(quitHub:))]
            fn quit_hub(&self, _sender: Option<&AnyObject>) {
                post(Request::Quit);
            }
        }
    );

    impl MenuTarget {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(());
            unsafe { msg_send![super(this), init] }
        }
    }

    /// メニューバーの項目。AppKit はメインスレッド専用なので thread_local に置く
    /// (`init` も GPUI の UI ティックもメインスレッドで動く)。
    struct Tray {
        item: Retained<NSStatusItem>,
        /// NSMenuItem は target を弱参照で持つので、ここで生かしておく。
        target: Retained<MenuTarget>,
        /// 最後に反映した電池表示 (変わったときだけメニューを作り直す)。
        shown: Option<Vec<BatteryReading>>,
    }

    thread_local! {
        static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    }

    pub fn start_tray() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let created = TRAY.with_borrow_mut(|tray| {
            if tray.is_some() {
                return false;
            }
            let item =
                NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
            if let Some(button) = item.button(mtm) {
                let symbol = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    &NSString::from_str(TRAY_SYMBOL),
                    Some(&NSString::from_str("Device HUB")),
                );
                if let Some(img) = symbol {
                    // テンプレート画像: メニューバーの明暗に合わせて OS が色を付ける。
                    img.setTemplate(true);
                    button.setImage(Some(&img));
                }
                button.setImagePosition(NSCellImagePosition::ImageLeft);
            }
            let target = MenuTarget::new(mtm);
            // 2 つ目の起動 (single_instance) からの「開く」も同じ target で受ける。
            // 隠れている (非アクティブ) 間も届くよう DeliverImmediately で登録する。
            // SAFETY: openHub: は MenuTarget が実装し、引数 (NSNotification) は使わない。
            unsafe {
                NSDistributedNotificationCenter::defaultCenter()
                    .addObserver_selector_name_object_suspensionBehavior(
                        &target,
                        sel!(openHub:),
                        Some(&NSString::from_str(SHOW_NOTIFICATION)),
                        None,
                        NSNotificationSuspensionBehavior::DeliverImmediately,
                    );
            }
            *tray = Some(Tray {
                item,
                target,
                shown: None,
            });
            true
        });
        if created {
            // 電池がまだ読めていなくても 開く / 終了 のメニューは付けておく。
            set_status(&[]);
            TRAY_UP.store(true, Ordering::Release);
        }
    }

    pub fn set_status(readings: &[BatteryReading]) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        TRAY.with_borrow_mut(|tray| {
            let Some(tray) = tray else {
                return;
            };
            if tray.shown.as_deref() == Some(readings) {
                return;
            }
            tray.shown = Some(readings.to_vec());
            if let Some(button) = tray.item.button(mtm) {
                button.setTitle(&NSString::from_str(&menu_title(readings)));
                button.setToolTip(Some(&NSString::from_str(&tooltip(readings))));
            }
            tray.item
                .setMenu(Some(&build_menu(mtm, &tray.target, readings)));
            if std::env::var_os("DEVHUB_TRAY_LOG").is_some() {
                log_status(mtm, &tray.item);
            }
        });
    }

    /// 電池 1 台ずつ (押せない行) → 区切り → 開く / 終了。
    fn build_menu(
        mtm: MainThreadMarker,
        target: &MenuTarget,
        readings: &[BatteryReading],
    ) -> Retained<NSMenu> {
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        for r in readings {
            let row = menu_item(mtm, &reading_label(r), None, target);
            row.setEnabled(false);
            menu.addItem(&row);
        }
        if !readings.is_empty() {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
        menu.addItem(&menu_item(
            mtm,
            "Device HUB を開く",
            Some(sel!(openHub:)),
            target,
        ));
        menu.addItem(&menu_item(mtm, "終了", Some(sel!(quitHub:)), target));
        menu
    }

    fn menu_item(
        mtm: MainThreadMarker,
        title: &str,
        action: Option<Sel>,
        target: &MenuTarget,
    ) -> Retained<NSMenuItem> {
        // SAFETY: action は MenuTarget が実装するセレクタだけを渡す。
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(title),
                action,
                &NSString::new(),
            )
        };
        if action.is_some() {
            // SAFETY: target は Tray が生かしている。
            unsafe { item.setTarget(Some(target)) };
        }
        item
    }

    /// `DEVHUB_TRAY_LOG` 指定時: 実際の NSStatusItem から読み戻した表示を stderr へ出す。
    fn log_status(mtm: MainThreadMarker, item: &NSStatusItem) {
        let button = item.button(mtm);
        let title = button
            .as_ref()
            .map(|b| b.title().to_string())
            .unwrap_or_default();
        let tip = button
            .as_ref()
            .and_then(|b| b.toolTip())
            .map(|t| t.to_string())
            .unwrap_or_default();
        // 絵 (SF Symbol) が付いているか。名前が解決できないと None のまま。
        let image = button
            .as_ref()
            .and_then(|b| b.image())
            .map(|i| format!("{TRAY_SYMBOL} template={}", i.isTemplate()));
        let rows: Vec<String> = item
            .menu(mtm)
            .map(|m| {
                (0..m.numberOfItems())
                    .filter_map(|i| m.itemAtIndex(i))
                    .map(|it| it.title().to_string())
                    .collect()
            })
            .unwrap_or_default();
        // 項目の窓 (メニューバーの層 25)。macOS 26 ではコントロールセンターが描くため
        // CGWindowList にはこのプロセスの窓として出ない — ここで直接確かめる。
        let window = button.as_ref().and_then(|b| b.window()).map(|w| {
            let f = w.frame();
            format!(
                "level={} visible={} size={}x{}",
                w.level(),
                w.isVisible(),
                f.size.width,
                f.size.height
            )
        });
        eprintln!("[tray] title={title:?} tooltip={tip:?} image={image:?} menu={rows:?} window={window:?}");
    }

    /// 検証用 (tests/tray_macos.rs): 実物の NSStatusItem。
    #[doc(hidden)]
    pub fn status_item() -> Option<Retained<NSStatusItem>> {
        MainThreadMarker::new()?;
        TRAY.with_borrow(|tray| tray.as_ref().map(|t| t.item.clone()))
    }

    pub fn remove_tray() {
        if MainThreadMarker::new().is_some() {
            TRAY.with_borrow_mut(|tray| {
                if let Some(t) = tray.take() {
                    NSStatusBar::systemStatusBar().removeStatusItem(&t.item);
                    // SAFETY: start_tray で登録した observer をそのまま外す。
                    unsafe {
                        NSDistributedNotificationCenter::defaultCenter()
                            .removeObserver_name_object(&t.target, None, None);
                    }
                }
            });
        }
        TRAY_UP.store(false, Ordering::Release);
    }

    /// LaunchAgent のラベル (= plist のファイル名)。配布用 .app の CFBundleIdentifier と同じ。
    const AGENT_ID: &str = "com.devicehub.DeviceHub";

    fn agent_path() -> Option<std::path::PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(
            std::path::PathBuf::from(home)
                .join("Library/LaunchAgents")
                .join(format!("{AGENT_ID}.plist")),
        )
    }

    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    /// ログイン時に `<exe> --background` を 1 回起動する LaunchAgent。
    fn launch_agent_plist(exe: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{AGENT_ID}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>{BACKGROUND_ARG}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
            xml_escape(exe)
        )
    }

    /// plist が今の実行ファイルを指しているか。
    fn agent_points_at(plist: &str, exe: &str) -> bool {
        plist.contains(&format!("<string>{}</string>", xml_escape(exe)))
    }

    pub fn autostart_enabled() -> bool {
        let (Some(path), Ok(exe)) = (agent_path(), std::env::current_exe()) else {
            return false;
        };
        agent_enabled_at(&path, &exe.to_string_lossy())
    }

    pub fn set_autostart(on: bool) -> Result<(), String> {
        let path = agent_path().ok_or("ホームフォルダが分かりません")?;
        let exe = std::env::current_exe().map_err(|_| "実行ファイルの場所が分かりません")?;
        set_agent_at(&path, &exe.to_string_lossy(), on)
    }

    /// 別の場所の実行ファイルを指していたら「無効」扱い (移動後に設定し直させる)。
    fn agent_enabled_at(path: &std::path::Path, exe: &str) -> bool {
        std::fs::read_to_string(path).is_ok_and(|p| agent_points_at(&p, exe))
    }

    fn set_agent_at(path: &std::path::Path, exe: &str, on: bool) -> Result<(), String> {
        if !on {
            return match std::fs::remove_file(path) {
                Ok(()) => Ok(()),
                // 元から無いのも成功扱い。
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("LaunchAgent を削除できません ({e})")),
            };
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("LaunchAgents フォルダを作れません ({e})"))?;
        }
        crate::atomic::write(path, &launch_agent_plist(exe))
            .map_err(|e| format!("LaunchAgent を書けません ({e})"))
    }

    /// 設定フォルダの `instance.lock` を flock で掴む。掴めなければ先に居るプロセスへ
    /// 分散通知で「開く」を頼んで false を返す (Windows の名前付きミューテックスと同じ役)。
    pub fn single_instance() -> bool {
        /// 掴んだロックはプロセスが終わるまで持ち続ける (終了で OS が外す)。
        static LOCK: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
        let Some(dir) = crate::prefs::dir() else {
            return true;
        };
        let _ = std::fs::create_dir_all(&dir);
        let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("instance.lock"))
        else {
            return true;
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = LOCK.set(file);
                true
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                // SAFETY: userInfo は渡さない。
                unsafe {
                    NSDistributedNotificationCenter::defaultCenter()
                        .postNotificationName_object_userInfo_deliverImmediately(
                            &NSString::from_str(SHOW_NOTIFICATION),
                            None,
                            None,
                            true,
                        );
                }
                false
            }
            // ロックできないファイルシステム: 二重起動の防止は諦めて起動する。
            Err(std::fs::TryLockError::Error(_)) => true,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn launch_agent_runs_this_exe_in_background_at_login() {
            let exe = "/Applications/Device HUB.app/Contents/MacOS/device-hub";
            let plist = launch_agent_plist(exe);
            assert!(plist.contains("<string>com.devicehub.DeviceHub</string>"));
            assert!(plist.contains(
                "<string>/Applications/Device HUB.app/Contents/MacOS/device-hub</string>\n\t\t<string>--background</string>"
            ));
            assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"));
            assert!(agent_points_at(&plist, exe));
            assert!(!agent_points_at(&plist, "/tmp/device-hub"));
        }

        #[test]
        fn autostart_toggle_writes_and_removes_the_agent() {
            let dir = std::env::temp_dir().join(format!("devhub-agent-{}", std::process::id()));
            let path = dir.join("LaunchAgents").join(format!("{AGENT_ID}.plist"));
            let exe = "/Applications/Device HUB.app/Contents/MacOS/device-hub";
            assert!(!agent_enabled_at(&path, exe));
            set_agent_at(&path, exe, true).unwrap();
            assert!(agent_enabled_at(&path, exe));
            // 実行ファイルを動かしたら無効扱い。
            assert!(!agent_enabled_at(&path, "/tmp/device-hub"));
            set_agent_at(&path, exe, false).unwrap();
            assert!(!path.exists());
            // 元から無いものを消すのも成功。
            set_agent_at(&path, exe, false).unwrap();
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn launch_agent_escapes_the_path() {
            let plist = launch_agent_plist("/Users/a&b/<x>/device-hub");
            assert!(plist.contains("<string>/Users/a&amp;b/&lt;x&gt;/device-hub</string>"));
            assert!(agent_points_at(&plist, "/Users/a&b/<x>/device-hub"));
        }
    }
}

// ==================================================================== その他 (ビルドだけ通す)

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn autostart_enabled() -> bool {
        false
    }
    pub fn set_autostart(_on: bool) -> Result<(), String> {
        Err("スタートアップ登録は Windows のみ対応です".into())
    }
    pub fn start_tray() {}
    pub fn remove_tray() {}
    pub fn single_instance() -> bool {
        true
    }
    pub fn set_status(_readings: &[super::BatteryReading]) {}
}

#[cfg(target_os = "macos")]
pub use imp::{status_item, TRAY_SYMBOL};
#[cfg(windows)]
pub use imp::{hide_window, show_window, window_hidden};
pub use imp::{remove_tray, set_status, single_instance, start_tray};

/// スタートアップ登録の状態 (0 = 未確認, 1 = 無効, 2 = 有効)。描画のたびに
/// レジストリを読まないようキャッシュする。
static AUTOSTART: AtomicU8 = AtomicU8::new(0);

/// ログイン時に自動起動するか (Windows はレジストリ、macOS は LaunchAgent が正)。
pub fn autostart_enabled() -> bool {
    match AUTOSTART.load(Ordering::Acquire) {
        0 => {
            let on = imp::autostart_enabled();
            AUTOSTART.store(if on { 2 } else { 1 }, Ordering::Release);
            on
        }
        v => v == 2,
    }
}

/// スタートアップ登録を切り替える。
pub fn set_autostart(on: bool) -> Result<(), String> {
    imp::set_autostart(on)?;
    AUTOSTART.store(if on { 2 } else { 1 }, Ordering::Release);
    Ok(())
}

/// アプリを終了する (トレイの「終了」・最後の窓を閉じたとき・macOS の ⌘Q で共通)。
/// 先にトレイアイコンを消す (残ると幽霊アイコンになる)。
pub fn quit(cx: &gpui_kit::App) {
    remove_tray();
    cx.quit();
}

/// 起動時の初期化: トレイを出し、× の挙動を prefs に合わせる。
pub fn init(prefs: &mut crate::prefs::Prefs) {
    set_close_to_tray(prefs.close_to_tray);
    start_tray();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(name: &str, percent: u8, charging: bool) -> BatteryReading {
        BatteryReading {
            name: name.into(),
            percent,
            charging,
        }
    }

    #[test]
    fn tooltip_lists_each_device_after_the_app_name() {
        assert_eq!(tooltip(&[]), "Device HUB");
        assert_eq!(
            tooltip(&[
                reading("HTS Plus Pro", 87, false),
                reading("SU66 Max", 40, true)
            ]),
            "Device HUB · HTS Plus Pro 87% · SU66 Max 40% 充電中"
        );
    }

    #[test]
    fn menu_title_is_compact_and_marks_charging() {
        assert_eq!(menu_title(&[]), "");
        assert_eq!(menu_title(&[reading("HTS Plus Pro", 87, false)]), "87%");
        assert_eq!(
            menu_title(&[
                reading("HTS Plus Pro", 87, false),
                reading("SU66 Max", 40, true)
            ]),
            "87% · \u{26A1}\u{FE0E}40%"
        );
    }

    #[test]
    fn quit_is_not_overwritten_by_show() {
        post(Request::Quit);
        post(Request::Show);
        assert_eq!(take_request(), Some(Request::Quit));
        assert_eq!(take_request(), None);
        post(Request::Show);
        assert_eq!(take_request(), Some(Request::Show));
    }
}
