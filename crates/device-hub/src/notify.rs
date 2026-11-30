//! OS の通知 (Windows はトースト、macOS は通知センター)。

/// 「Device HUB」名義で通知を 1 件出す。
///
/// macOS の notify-rust (mac-notification-sys) は呼んだスレッドで配達確認を待ち、
/// メインスレッドでは実行ループを入れ子で回す。UI スレッドから呼ぶと窓が固まる
/// (実測で 2 分) ので、macOS だけ使い捨てのスレッドから出す。
pub fn show(body: String) {
    let send = move || {
        let _ = notify_rust::Notification::new()
            .summary("Device HUB")
            .body(&body)
            .show();
    };
    #[cfg(target_os = "macos")]
    std::thread::spawn(send);
    #[cfg(not(target_os = "macos"))]
    send();
}
