//! QMK VIA ドライバ経路の書き込み往復 (オペレーターが実機で確かめる用)。
//!
//! **既定では何も書かない** — 対象と手順を表示するだけ。フラグを付けた項目だけを書き、
//! 読み戻して確かめたあと、必ず元の値に戻してもう一度読み戻す。
//!
//! ```bash
//! cargo run -p devhub-hid --example viae2e                          # 計画の表示だけ
//! cargo run -p devhub-hid --example viae2e -- --write-key           # キー 1 個 (最上位層の Esc 位置)
//! cargo run -p devhub-hid --example viae2e -- --write-key --layer 7 --key 0
//! cargo run -p devhub-hid --example viae2e -- --write-lighting      # 照明の速度 (保存 0x09 を伴う)
//! cargo run -p devhub-hid --example viae2e -- --write-macro         # 空きマクロスロット 1 本
//! ```
//!
//! - `--write-key`: 層 `--layer` (既定 = 最上位層) の layout index `--key` (既定 0 = Esc) を
//!   F13 (元が F13 なら F14) に変え、読み戻し → 元の割り当てに戻し → 読み戻し。
//!   純正の既定キーマップでは最上位層 (L7) へ切り替えるキーが無いので、打鍵に影響しない。
//! - `--write-lighting`: 速度を 16 だけ変え、読み戻し → 元の状態に戻し → 読み戻し。
//! - `--write-macro`: 最初の空きスロットに「F13 を押して離す」を書き、読み戻し → 空に戻し → 読み戻し。
//!
//! キーボードは USB-C の有線モードで挿す。VIA (ブラウザ) を同時に開かない。

use devhub_core::backend::DeviceDriver;
use devhub_core::model::*;

#[derive(Default)]
struct Opts {
    key: bool,
    lighting: bool,
    macro_: bool,
    layer: Option<u8>,
    key_index: usize,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--write-key" => o.key = true,
            "--write-lighting" => o.lighting = true,
            "--write-macro" => o.macro_ = true,
            "--layer" => {
                let v = it.next().ok_or("--layer の値がありません")?;
                o.layer = Some(v.parse().map_err(|e| format!("--layer {v}: {e}"))?);
            }
            "--key" => {
                let v = it.next().ok_or("--key の値がありません")?;
                o.key_index = v.parse().map_err(|e| format!("--key {v}: {e}"))?;
            }
            _ => return Err(format!("不明な引数 {a}")),
        }
    }
    Ok(o)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let o = parse(&args).unwrap_or_else(|e| {
        eprintln!("引数エラー: {e}");
        std::process::exit(2);
    });
    let hub = devhub_hid::connect().expect("hidapi");
    let list = hub.scan().expect("scan");
    let Some(dev) = list.iter().find(|d| d.driver == DriverKind::Via) else {
        eprintln!("VIA キーボードが見つかりません (USB-C の有線モードで挿しているか確認)");
        std::process::exit(1);
    };
    let d = hub.driver(&dev.id).expect("driver");
    println!(
        "== device: {} {:?} firmware={:?}",
        dev.id,
        d.info().name,
        d.info().firmware
    );
    let caps = d.caps();
    let kc = caps.keyboard.clone().expect("keyboard caps");
    let layer = o.layer.unwrap_or(kc.layers.len().saturating_sub(1) as u8);
    let Some(target_key) = kc.layout.get(o.key_index) else {
        eprintln!("--key {} は範囲外 (0..{})", o.key_index, kc.layout.len());
        std::process::exit(2);
    };

    let mut ok = true;
    if !(o.key || o.lighting || o.macro_) {
        println!("書き込みフラグが無いので何も書きません。手順:");
        println!(
            "  --write-key      層 {layer} ({}) のキー {:?} を F13 にして戻す",
            kc.layers.get(layer as usize).cloned().unwrap_or_default(),
            target_key.label
        );
        println!("  --write-lighting 照明の速度を 16 変えて戻す");
        println!("  --write-macro    空きマクロスロットに F13 の押下を書いて空に戻す");
        return;
    }
    if o.key {
        ok &= key_round_trip(d.as_ref(), layer, o.key_index, &target_key.label);
    }
    if o.lighting {
        ok &= lighting_round_trip(d.as_ref(), &caps);
    }
    if o.macro_ {
        ok &= macro_round_trip(d.as_ref());
    }
    println!("== {}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        std::process::exit(1);
    }
}

fn read_keyboard(d: &dyn DeviceDriver) -> Result<DeviceState, String> {
    d.read().map_err(|e| format!("read 失敗: {e}"))
}

/// `step` の結果を表示して真偽を返す。
fn check(step: &str, got: impl std::fmt::Debug, want: impl std::fmt::Debug) -> bool {
    let (g, w) = (format!("{got:?}"), format!("{want:?}"));
    let pass = g == w;
    println!(
        "   {} {step}: {g}{}",
        if pass { "ok " } else { "NG " },
        if pass {
            String::new()
        } else {
            format!(" (期待 {w})")
        }
    );
    pass
}

/// 読み戻しが失敗していれば NG、読めていれば `check`。
fn verified<T: std::fmt::Debug>(step: &str, got: Result<T, String>, want: T) -> bool {
    match got {
        Ok(g) => check(step, g, want),
        Err(e) => {
            println!("   NG {step}: {e}");
            false
        }
    }
}

fn key_at(d: &dyn DeviceDriver, layer: u8, key: usize) -> Result<KeyAction, String> {
    let s = read_keyboard(d)?;
    s.keyboard
        .and_then(|k| k.keymap.get(layer as usize)?.get(key).copied())
        .ok_or_else(|| format!("層 {layer} キー {key} が読めません"))
}

fn key_round_trip(d: &dyn DeviceDriver, layer: u8, key: usize, label: &str) -> bool {
    println!("== キー往復: 層 {layer} / {label:?} (layout index {key})");
    let run = || -> Result<bool, String> {
        let orig = key_at(d, layer, key)?;
        let target = if orig == KeyAction::Code(0x68) {
            KeyAction::Code(0x69)
        } else {
            KeyAction::Code(0x68)
        };
        println!("   元の割り当て: {orig:?} → {target:?} を書く");
        let set = |action| {
            d.apply(&Change::KeyMap { layer, key, action })
                .map_err(|e| format!("apply 失敗: {e}"))
        };
        set(target)?;
        // 読み戻しが失敗しても元に戻してから結果を出す。
        let after = key_at(d, layer, key);
        set(orig)?;
        let mut pass = verified("書いて読み戻し", after, target);
        pass &= check("戻して読み戻し", key_at(d, layer, key)?, orig);
        Ok(pass)
    };
    run().unwrap_or_else(|e| {
        println!("   NG {e}");
        false
    })
}

fn lighting_round_trip(d: &dyn DeviceDriver, caps: &Capabilities) -> bool {
    let Some(area) = caps.lighting.first() else {
        println!("== 照明往復: caps に照明が無いので飛ばす");
        return true;
    };
    println!("== 照明往復: area {} {:?}", area.id, area.name);
    let lighting = |d: &dyn DeviceDriver| -> Result<LightingState, String> {
        read_keyboard(d)?
            .lighting
            .remove(&area.id)
            .ok_or_else(|| "照明が読めません".to_string())
    };
    let run = || -> Result<bool, String> {
        let orig = lighting(d)?;
        let mut target = orig.clone();
        target.speed = if orig.speed >= 128 {
            orig.speed - 16
        } else {
            orig.speed + 16
        };
        println!(
            "   元: on={} effect={} 明るさ={} 速度={} 色=#{:06X} → 速度 {}",
            orig.on,
            orig.effect,
            orig.brightness,
            orig.speed,
            orig.color.to_hex(),
            target.speed
        );
        let set = |state: &LightingState| {
            d.apply(&Change::Lighting {
                area: area.id,
                state: state.clone(),
            })
            .map_err(|e| format!("apply 失敗: {e}"))
        };
        set(&target)?;
        let after = lighting(d).map(|l| l.speed);
        set(&orig)?;
        let mut pass = verified("書いて読み戻し (速度)", after, target.speed);
        let back = lighting(d)?;
        pass &= check(
            "戻して読み戻し (on, effect, 速度, 色)",
            (back.on, back.effect, back.speed, back.color),
            (orig.on, orig.effect, orig.speed, orig.color),
        );
        // 明るさは本体の最大輝度に縮めて保存されるので ±1 の丸めを許す。
        pass &= check(
            "戻して読み戻し (明るさ ±1)",
            back.brightness.abs_diff(orig.brightness) <= 1,
            true,
        );
        Ok(pass)
    };
    run().unwrap_or_else(|e| {
        println!("   NG {e}");
        false
    })
}

fn macro_round_trip(d: &dyn DeviceDriver) -> bool {
    let macros = |d: &dyn DeviceDriver| -> Result<Vec<Option<MacroDef>>, String> {
        Ok(read_keyboard(d)?
            .keyboard
            .map(|k| k.macros)
            .unwrap_or_default())
    };
    let run = || -> Result<bool, String> {
        let Some(slot) = macros(d)?.iter().position(Option::is_none) else {
            println!("== マクロ往復: 空きスロットが無いので飛ばす");
            return Ok(true);
        };
        println!("== マクロ往復: スロット {} (空)", slot + 1);
        let ev = |edge| MacroEvent {
            input: MacroInput::Key(0x68),
            edge,
            delay_ms: 0,
        };
        let def = MacroDef {
            name: format!("マクロ {}", slot + 1),
            events: vec![ev(MacroEdge::Down), ev(MacroEdge::Up)],
            mode: 0,
            repeat: 1,
        };
        let set = |def: Option<MacroDef>| {
            d.apply(&Change::Macro { slot, def })
                .map_err(|e| format!("apply 失敗: {e}"))
        };
        set(Some(def.clone()))?;
        let got = macros(d).map(|m| m.get(slot).cloned().flatten().map(|m| m.events));
        set(None)?;
        let mut pass = verified("書いて読み戻し", got, Some(def.events.clone()));
        pass &= check(
            "空に戻して読み戻し",
            macros(d)?.get(slot).cloned().flatten().is_none(),
            true,
        );
        Ok(pass)
    };
    run().unwrap_or_else(|e| {
        println!("   NG {e}");
        false
    })
}
