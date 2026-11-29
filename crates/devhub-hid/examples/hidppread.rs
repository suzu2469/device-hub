//! Logicool HID++ 2.0 ドライバ経路の実機確認 — `connect()` → scan → driver → info / caps / read。
//!
//! 既定は**読み取りだけ**。書き込みフラグはオペレーターの E2E 用で、1 件ずつ apply して
//! 読み直した値を表示する (オンボードプロファイルのセクタを書き換えるので、
//! 事前に `hidppprobe` の `DEVHUB_DUMP=0000,0001,...` でバックアップを取ること)。
//!
//! ```bash
//! cargo run -p devhub-hid --example hidppread                     # 読み取りのみ
//! cargo run -p devhub-hid --example hidppread -- --pid c539       # 機器を PID で選ぶ
//! cargo run -p devhub-hid --example hidppread -- --dpi 1 1600     # ステージ 1 を 1600 に
//! ```
//!
//! 書き込みフラグ (複数可、書いた順に実行):
//! - `--dpi <stage> <value>`   ステージの DPI (stage = 現在数ならステージ追加)
//! - `--rate <hz>`             ポーリングレート (125/250/500/1000)
//! - `--button <slot> <spec>`  left right middle back forward disabled dpi-cycle dpi-up
//!   dpi-down profile-cycle wheel-left wheel-right key:<usage hex>[:<mods hex>] media:<name>
//! - `--led <area> off|fixed:RRGGBB|cycle:<speed 1-20>`
//! - `--mode onboard|host`     設定の保存先 (setOnboardMode)
//! - `--active <stage>`        現在の DPI ステージ

use devhub_core::model::*;
use std::time::Duration;

enum Op {
    Dpi(usize, u32),
    Rate(i64),
    Button(usize, ButtonAction),
    Led(u8, String),
    Mode(i64),
    Active(usize),
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (pid, ops) = match parse(&args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("引数エラー: {e}");
            std::process::exit(2);
        }
    };

    let hub = devhub_hid::connect().expect("hidapi");
    let list = hub.scan().expect("scan");
    let Some(dev) = list
        .iter()
        .find(|d| d.driver == DriverKind::Hidpp && pid.is_none_or(|p| p == d.pid))
    else {
        eprintln!("HID++ デバイスが見つかりません");
        std::process::exit(1);
    };
    println!(
        "== device: {} ({:04x}:{:04x} {:?}, 仮名 {:?})",
        dev.id, dev.vid, dev.pid, dev.transport, dev.name
    );
    let d = hub.driver(&dev.id).expect("driver");

    // 無線で寝ていれば起きるまで待つ (マウスを動かす)。
    let mut i = d.info();
    for _ in 0..15 {
        if !i.asleep && i.model.starts_with("logi:") {
            break;
        }
        println!("   (応答待ち — マウスを動かしてください)");
        std::thread::sleep(Duration::from_millis(400));
        i = d.info();
    }
    println!(
        "== info: name={:?} model={:?} firmware={:?} battery={:?} asleep={}",
        i.name, i.model, i.firmware, i.battery, i.asleep
    );

    let c = d.caps();
    print_caps(&c);

    let s = match d.read() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("read: {e}");
            std::process::exit(1);
        }
    };
    print_state(&c, &s);

    for op in ops {
        let cur = d.read().expect("read");
        let (label, change) = match op {
            Op::Dpi(stage, value) => {
                let m = cur.mouse.as_ref().expect("mouse");
                let mut stages = m.stages.clone();
                match stage.cmp(&stages.len()) {
                    std::cmp::Ordering::Less => stages[stage].x = value,
                    std::cmp::Ordering::Equal => stages.push(DpiStage {
                        x: value,
                        y: None,
                        color: Rgb::default(),
                        enabled: true,
                    }),
                    std::cmp::Ordering::Greater => panic!("ステージ {stage} はありません"),
                }
                (
                    format!("--dpi {stage} {value}"),
                    Change::DpiStages {
                        stages,
                        active: m.active_stage,
                    },
                )
            }
            Op::Rate(hz) => (
                format!("--rate {hz}"),
                Change::Setting {
                    id: "polling".into(),
                    value: SettingValue::Choice(hz),
                },
            ),
            Op::Button(slot, action) => (
                format!("--button {slot} {action:?}"),
                Change::Button { slot, action },
            ),
            Op::Led(area, spec) => {
                let mut st = cur.lighting.get(&area).cloned().expect("lighting area");
                if spec == "off" {
                    st.on = false;
                } else if let Some(hex) = spec.strip_prefix("fixed:") {
                    st.on = true;
                    st.effect = 0x01;
                    st.color = Rgb::hex(u32::from_str_radix(hex, 16).expect("RRGGBB"));
                } else if let Some(sp) = spec.strip_prefix("cycle:") {
                    st.on = true;
                    st.effect = 0x03;
                    st.speed = sp.parse().expect("speed");
                } else {
                    panic!("--led {spec}");
                }
                (
                    format!("--led {area} {spec}"),
                    Change::Lighting { area, state: st },
                )
            }
            Op::Mode(m) => (
                format!("--mode {m}"),
                Change::Setting {
                    id: "onboard_mode".into(),
                    value: SettingValue::Choice(m),
                },
            ),
            Op::Active(a) => (format!("--active {a}"), Change::ActiveStage(a)),
        };
        println!("== apply {label}");
        if let Err(e) = d.apply(&change) {
            println!("   失敗: {e}");
            continue;
        }
        let after = d.read().expect("re-read");
        let m = after.mouse.as_ref();
        match &change {
            Change::DpiStages { .. } | Change::ActiveStage(_) => println!(
                "   読み直し: stages={:?} active={:?}",
                m.map(|m| m.stages.iter().map(|s| s.x).collect::<Vec<_>>()),
                m.map(|m| m.active_stage)
            ),
            Change::Setting { id, .. } => {
                println!("   読み直し: {id} = {:?}", after.settings.get(id))
            }
            Change::Button { slot, .. } => println!(
                "   読み直し: button {slot} = {:?}",
                m.and_then(|m| m.buttons.get(*slot))
            ),
            Change::Lighting { area, .. } => {
                println!(
                    "   読み直し: lighting {area} = {:?}",
                    after.lighting.get(area)
                )
            }
            _ => {}
        }
    }
}

fn print_caps(c: &Capabilities) {
    println!("== caps:");
    for s in &c.settings {
        let opts = match &s.kind {
            SettingKind::Choice { options } => options
                .iter()
                .map(|o| format!("{}={}", o.value, o.label))
                .collect::<Vec<_>>()
                .join(", "),
            k => format!("{k:?}"),
        };
        println!(
            "   setting {} 「{}」 [{}] ({})",
            s.id, s.label, opts, s.section
        );
    }
    if let Some(m) = &c.mouse {
        println!(
            "   dpi {}..{} step {}, stages {}..{}",
            m.dpi_min, m.dpi_max, m.dpi_step, m.min_stages, m.max_stages
        );
        println!("   buttons ({}):", m.buttons.len());
        for (k, b) in m.buttons.iter().enumerate() {
            println!("     {k}: {}", b.name);
        }
        println!("   button kinds: {:?}", m.button_kinds);
    }
    println!("   profiles: {:?}", c.profiles);
    for a in &c.lighting {
        let fx: Vec<String> = a
            .effects
            .iter()
            .map(|e| format!("{:#04x} {}", e.id, e.name))
            .collect();
        println!(
            "   light {} 「{}」 effects [{}] brightness≤{} speed≤{}",
            a.id,
            a.name,
            fx.join(", "),
            a.brightness_max,
            a.speed_max
        );
    }
    println!("   battery: {}", c.battery);
}

fn print_state(c: &Capabilities, s: &DeviceState) {
    println!("== state:");
    for (k, v) in &s.settings {
        println!("   {k} = {v:?}");
    }
    println!("   profile.active = {}", s.profile.active);
    if let Some(m) = &s.mouse {
        let dpis: Vec<u32> = m.stages.iter().map(|s| s.x).collect();
        println!("   stages = {dpis:?} active = {}", m.active_stage);
        let names = c
            .mouse
            .as_ref()
            .map(|m| m.buttons.as_slice())
            .unwrap_or(&[]);
        for (k, b) in m.buttons.iter().enumerate() {
            let n = names.get(k).map(|n| n.name.as_str()).unwrap_or("?");
            println!("   button {k} {n}: {b:?}");
        }
    }
    for (a, l) in &s.lighting {
        println!(
            "   light {a}: on={} effect={:#04x} color=#{:06X} brightness={} speed={}",
            l.on,
            l.effect,
            l.color.to_hex(),
            l.brightness,
            l.speed
        );
    }
}

fn parse(args: &[String]) -> Result<(Option<u16>, Vec<Op>), String> {
    let mut pid = None;
    let mut ops = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--pid" => {
                let v = next("--pid", &mut it)?;
                pid = Some(u16::from_str_radix(&v, 16).map_err(|e| e.to_string())?);
            }
            "--dpi" => {
                let st = num(&next("--dpi", &mut it)?)?;
                let v = num(&next("--dpi", &mut it)?)?;
                ops.push(Op::Dpi(st, v as u32));
            }
            "--rate" => ops.push(Op::Rate(num(&next("--rate", &mut it)?)? as i64)),
            "--button" => {
                let slot = num(&next("--button", &mut it)?)?;
                let spec = next("--button", &mut it)?;
                ops.push(Op::Button(slot, button_spec(&spec)?));
            }
            "--led" => {
                let area = num(&next("--led", &mut it)?)? as u8;
                ops.push(Op::Led(area, next("--led", &mut it)?));
            }
            "--mode" => ops.push(Op::Mode(match next("--mode", &mut it)?.as_str() {
                "onboard" => 1,
                "host" => 2,
                m => return Err(format!("--mode {m}")),
            })),
            "--active" => ops.push(Op::Active(num(&next("--active", &mut it)?)?)),
            x => return Err(format!("不明な引数 {x}")),
        }
    }
    Ok((pid, ops))
}

fn next(what: &str, it: &mut std::slice::Iter<String>) -> Result<String, String> {
    it.next().cloned().ok_or(format!("{what} の値がありません"))
}

fn num(s: &str) -> Result<usize, String> {
    s.parse().map_err(|_| format!("数値ではありません: {s}"))
}

fn button_spec(s: &str) -> Result<ButtonAction, String> {
    use ButtonAction::*;
    Ok(match s {
        "left" => Mouse(MouseFn::Left),
        "right" => Mouse(MouseFn::Right),
        "middle" => Mouse(MouseFn::Middle),
        "back" => Mouse(MouseFn::Back),
        "forward" => Mouse(MouseFn::Forward),
        "wheel-left" => Mouse(MouseFn::ScrollLeft),
        "wheel-right" => Mouse(MouseFn::ScrollRight),
        "disabled" => Disabled,
        "dpi-cycle" => Dpi(DpiFn::Cycle),
        "dpi-up" => Dpi(DpiFn::Up),
        "dpi-down" => Dpi(DpiFn::Down),
        "profile-cycle" => ProfileCycle,
        _ => {
            if let Some(k) = s.strip_prefix("key:") {
                let mut p = k.split(':');
                let hex = |v: Option<&str>| {
                    u16::from_str_radix(v.unwrap_or("0"), 16).map_err(|e| e.to_string())
                };
                let usage = hex(p.next())?;
                let mods = hex(p.next())? as u8;
                Key(KeyStroke { mods, usage })
            } else if let Some(m) = s.strip_prefix("media:") {
                Media(match m {
                    "play" => MediaFn::PlayPause,
                    "stop" => MediaFn::Stop,
                    "next" => MediaFn::Next,
                    "prev" => MediaFn::Prev,
                    "volup" => MediaFn::VolumeUp,
                    "voldown" => MediaFn::VolumeDown,
                    "mute" => MediaFn::Mute,
                    _ => return Err(format!("media:{m}")),
                })
            } else {
                return Err(format!("ボタン指定 {s}"));
            }
        }
    })
}
