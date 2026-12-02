//! メニューバー (NSStatusItem) を実際に作り、表示とメニュー操作を確かめる。
//! AppKit はメインスレッド専用なので `harness = false` で main から直接走らせる。

#[cfg(target_os = "macos")]
fn main() {
    use device_hub::resident::{self, BatteryReading, Request};
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    let mtm = MainThreadMarker::new().expect("main thread");
    let _app = NSApplication::sharedApplication(mtm);

    resident::start_tray();
    assert!(resident::tray_active(), "status item was not created");

    let readings = vec![
        BatteryReading {
            name: "HTS Plus Pro".into(),
            percent: 87,
            charging: false,
        },
        BatteryReading {
            name: "SU66 Max".into(),
            percent: 40,
            charging: true,
        },
    ];
    resident::set_status(&readings);

    let item = resident::status_item().expect("status item");
    let button = item.button(mtm).expect("status item button");
    // 絵はキーボードの SF Symbol。名前がこの macOS で解決できないと画像が付かない。
    assert_eq!(resident::TRAY_SYMBOL, "keyboard");
    let image = button
        .image()
        .expect("status item image (SF Symbol が解決できない)");
    assert!(
        image.isTemplate(),
        "メニューバーの明暗に追従するテンプレート画像"
    );
    assert_eq!(button.title().to_string(), resident::menu_title(&readings));
    assert_eq!(
        button.toolTip().map(|t| t.to_string()),
        Some(resident::tooltip(&readings))
    );

    let menu = item.menu(mtm).expect("status item menu");
    let rows: Vec<(String, bool)> = (0..menu.numberOfItems())
        .filter_map(|i| menu.itemAtIndex(i))
        .map(|it| (it.title().to_string(), it.isEnabled()))
        .collect();
    assert_eq!(
        rows,
        [
            ("HTS Plus Pro 87%".to_string(), false),
            ("SU66 Max 40% 充電中".to_string(), false),
            (String::new(), false),
            ("Device HUB を開く".to_string(), true),
            ("終了".to_string(), true),
        ]
    );

    // メニューの項目を AppKit 経由で押す (クリックと同じ target/action が走る)。
    let index_of = |title: &str| rows.iter().position(|r| r.0 == title).unwrap() as isize;
    menu.performActionForItemAtIndex(index_of("Device HUB を開く"));
    assert_eq!(resident::take_request(), Some(Request::Show));
    menu.performActionForItemAtIndex(index_of("終了"));
    assert_eq!(resident::take_request(), Some(Request::Quit));

    // 電池が読めなくなったら 開く / 終了 だけに戻る。
    resident::set_status(&[]);
    assert_eq!(button.title().to_string(), "");
    assert_eq!(item.menu(mtm).unwrap().numberOfItems(), 2);

    resident::remove_tray();
    assert!(!resident::tray_active());
    assert!(resident::status_item().is_none());
    println!("tray_macos: ok");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
