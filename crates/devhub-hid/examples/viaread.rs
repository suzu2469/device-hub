//! QMK VIA ドライバ経路の読み取り確認 — `connect()` → scan → driver → info / caps / read。
//! **書き込みは一切しない** (送るのは読み取りコマンドだけ)。
//!
//! ```bash
//! cargo run -p devhub-hid --example viaread                 # 最初に見つかった VIA キーボード
//! cargo run -p devhub-hid --example viaread -- --pid 3255   # PID で選ぶ
//! ```
//!
//! キーボードは USB-C の**有線モード**で挿す (VIA の raw HID FF60:61 は有線のときだけ出る。
//! Bluetooth ではベンダー IF が無い)。VIA (ブラウザ) を同時に開かない。

use devhub_core::keys;
use devhub_core::model::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pid = match args.as_slice() {
        [] => None,
        [flag, v] if flag == "--pid" => match u16::from_str_radix(v.trim_start_matches("0x"), 16) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("引数エラー: --pid {v}: {e}");
                std::process::exit(2);
            }
        },
        _ => {
            eprintln!("使い方: viaread [--pid <hex>]");
            std::process::exit(2);
        }
    };

    let hub = devhub_hid::connect().expect("hidapi");
    let list = hub.scan().expect("scan");
    let Some(dev) = list
        .iter()
        .find(|d| d.driver == DriverKind::Via && pid.is_none_or(|p| p == d.pid))
    else {
        eprintln!("VIA キーボードが見つかりません (USB-C の有線モードで挿しているか確認)");
        std::process::exit(1);
    };
    println!(
        "== device: {} ({:04x}:{:04x} {:?}, supported={})",
        dev.id, dev.vid, dev.pid, dev.transport, dev.supported
    );
    let d = hub.driver(&dev.id).expect("driver");
    let i = d.info();
    println!(
        "== info: name={:?} model={:?} firmware={:?}",
        i.name, i.model, i.firmware
    );

    let c = d.caps();
    let Some(kc) = c.keyboard.as_ref() else {
        eprintln!("キーボードの caps がありません");
        std::process::exit(1);
    };
    println!(
        "== caps: {} キー / {} 層 {:?} / 組み合わせ={} / battery={}",
        kc.layout.len(),
        kc.layers.len(),
        kc.layers,
        kc.combos,
        c.battery
    );
    for g in &kc.catalog {
        println!("   候補 {:<8} {} 個", g.name, g.keys.len());
    }
    match &kc.macros {
        Some(m) => println!(
            "   マクロ {} スロット / 1 本最大 {} イベント / 待ち最大 {} ms",
            m.slots, m.max_events, m.max_delay_ms
        ),
        None => println!("   マクロ なし"),
    }
    for a in &c.lighting {
        println!(
            "   照明 area {} {:?}: エフェクト {} 個, 明るさ 0-{}, 速度 0-{}, ON/OFF={}",
            a.id,
            a.name,
            a.effects.len(),
            a.brightness_max,
            a.speed_max,
            a.switchable
        );
    }

    let s = match d.read() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("read 失敗: {e}");
            std::process::exit(1);
        }
    };
    let ks = s.keyboard.expect("keyboard state");
    for (li, layer) in ks.keymap.iter().enumerate() {
        let name = kc.layers.get(li).cloned().unwrap_or_default();
        let set: Vec<String> = kc
            .layout
            .iter()
            .zip(layer)
            .filter(|(_, a)| **a != KeyAction::Transparent)
            .map(|(k, a)| format!("{}={}", k.label, label(kc, a)))
            .collect();
        if set.is_empty() {
            println!("== {name}: (全キー透過)");
            continue;
        }
        println!("== {name}: {} キー", set.len());
        for line in set.chunks(8) {
            println!("   {}", line.join("  "));
        }
    }
    for (id, l) in &s.lighting {
        let area = c.lighting.iter().find(|a| a.id == *id);
        let eff = area
            .and_then(|a| a.effects.iter().find(|e| e.id == l.effect))
            .map(|e| e.name.clone())
            .unwrap_or_else(|| format!("#{}", l.effect));
        println!(
            "== 照明 area {id}: on={} effect={} ({eff}) 明るさ={} 速度={} 色=#{:06X}",
            l.on,
            l.effect,
            l.brightness,
            l.speed,
            l.color.to_hex()
        );
    }
    for (i, m) in ks.macros.iter().enumerate() {
        if let Some(m) = m {
            let ev: Vec<String> = m.events.iter().map(event).collect();
            println!(
                "== {} ({} イベント): {}",
                m.name,
                m.events.len(),
                ev.join(" ")
            );
        } else if i == 0 {
            println!("== マクロ 1: (空)");
        }
    }
    let used = ks.macros.iter().filter(|m| m.is_some()).count();
    println!("== マクロ: {used}/{} スロット使用", ks.macros.len());
}

/// UI の表示と同じ考え方の短い名前 (catalog の名前 → 無ければ 16 進)。
fn label(kc: &KeyboardCaps, a: &KeyAction) -> String {
    match a {
        KeyAction::None => "—".into(),
        KeyAction::Transparent => "▽".into(),
        KeyAction::Code(c) => match kc.code_label(*c) {
            Some((l, s)) => s.unwrap_or(l).to_string(),
            None => format!("0x{c:04X}"),
        },
        KeyAction::Combo { mods, code } => {
            let k = kc
                .code_label(*code)
                .map(|(l, s)| s.unwrap_or(l).to_string())
                .unwrap_or_else(|| format!("0x{code:02X}"));
            format!("{}{k}", keys::mods_label(*mods))
        }
        KeyAction::Macro(n) => format!("M{}", n + 1),
    }
}

fn event(e: &MacroEvent) -> String {
    let k = match e.input {
        MacroInput::Key(u) => keys::hid_short(u),
        MacroInput::Mouse(m) => keys::mouse_fn_name(m).into(),
    };
    let edge = match e.edge {
        MacroEdge::Down => "↓",
        MacroEdge::Up => "↑",
    };
    if e.delay_ms > 0 {
        format!("{k}{edge}+{}ms", e.delay_ms)
    } else {
        format!("{k}{edge}")
    }
}
