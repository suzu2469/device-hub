//! Logicool (Logitech) HID++ 2.0 マウス — LIGHTSPEED 受信機の先 (device index 1) と有線 (0xFF)。
//!
//! G Pro Wireless (046d:c539 経由) の実機で読み取りを検証。プロトコルの参考は
//! libratbag (`src/hidpp20.c`、MIT) と Solaar。docs/PROTOCOL_NOTES.md §6。
//!
//! - 通信は FF00:02 の long report 0x11 だけ (`link.rs`)。機能は 0x0001 FeatureSet で
//!   実行時に列挙し、持っている機能だけを `Capabilities` に出す。
//! - 永続設定はオンボードプロファイル (0x8100) のセクタに書く (`profile.rs`)。
//!   アプリを閉じても残る代わりに、マウスがオンボードモードのときだけ効く
//!   (G HUB は起動中マウスをホストモードに切り替える)。
//! - 状態は `Conn` の 1 本: 未確定 (寝ていて応答なし) → 確定 (機能表・caps 済み)。
//!   確定時に info の name/model を差し替えて `HubEvent::Info` を出すと、UI が
//!   セッションを開き直して caps を取り直す。

mod link;
mod profile;

use devhub_core::backend::*;
use devhub_core::model::*;
use devhub_core::registry;
use link::{Link, LinkError};
use profile::{decode_binding, decode_led, encode_binding, encode_led, Desc, DirEntry, Directory};
use profile::{Profile, MAX_BUTTONS, MAX_LEDS};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

type Events = Option<Arc<dyn Fn(HubEvent) + Send + Sync>>;
type DetectSink = Arc<Mutex<HashMap<String, (String, String)>>>;

/// feature id (HID++ 2.0 の機能番号)。
mod feat {
    pub const FEATURE_SET: u16 = 0x0001;
    pub const FW_VERSION: u16 = 0x0003;
    pub const DEVICE_NAME: u16 = 0x0005;
    pub const BATTERY_STATUS: u16 = 0x1000;
    pub const BATTERY_VOLTAGE: u16 = 0x1001;
    pub const UNIFIED_BATTERY: u16 = 0x1004;
    pub const ADJUSTABLE_DPI: u16 = 0x2201;
    pub const REPORT_RATE: u16 = 0x8060;
    pub const COLOR_LED_EFFECTS: u16 = 0x8070;
    pub const ONBOARD_PROFILES: u16 = 0x8100;
}

/// OnboardProfiles (0x8100) の関数番号とモード値。
mod ob {
    pub const GET_DESC: u8 = 0x0;
    pub const SET_MODE: u8 = 0x1;
    pub const GET_MODE: u8 = 0x2;
    pub const SET_PROFILE: u8 = 0x3;
    pub const GET_PROFILE: u8 = 0x4;
    pub const MEM_READ: u8 = 0x5;
    pub const MEM_ADDR_WRITE: u8 = 0x6;
    pub const MEM_WRITE: u8 = 0x7;
    pub const MEM_WRITE_END: u8 = 0x8;
    pub const GET_DPI_INDEX: u8 = 0xB;
    pub const SET_DPI_INDEX: u8 = 0xC;
    pub const MODE_ONBOARD: u8 = 1;
    pub const MODE_HOST: u8 = 2;
}

/// ユーザーディレクトリと ROM プロファイルのセクタ番号。
const USER_DIR: u16 = 0x0000;
const ROM_PROFILE: u16 = 0x0101;

const ASLEEP: &str = "マウスが応答しません (スリープ中?)";
const UNINITIALIZED: &str = "オンボードプロファイルが未初期化です";

// ==================================================================== 状態

/// 接続状態 — 機能表を読めたかどうかの 1 本だけ。
enum Conn {
    Unprobed,
    Ready(Box<Probed>),
}

/// 電池の読み方 (優先順 1004 > 1000 > 1001)。値は feature index。
#[derive(Clone, Copy, Debug)]
enum BatterySrc {
    Unified(u8),
    Status(u8),
    Voltage(u8),
}

/// AdjustableDpi (0x2201) のセンサー 0。
struct DpiSensor {
    idx: u8,
    min: u32,
    max: u32,
    step: u32,
}

/// ReportRate (0x8060)。`ms` は対応するレポート間隔 (昇順)。
struct ReportRate {
    idx: u8,
    ms: Vec<u8>,
}

/// 書き込み先プロファイルの一覧。
enum Profiles {
    /// ユーザーディレクトリの有効な行 (1 行以上)。
    User(Vec<DirEntry>),
    /// ディレクトリが未初期化 (CRC 不一致) — ROM プロファイルを読むだけ。
    RomOnly,
}

struct Onboard {
    idx: u8,
    desc: Desc,
    profiles: Profiles,
}

/// 機能表を読み終えた状態。
struct Probed {
    name: String,
    firmware: Option<String>,
    battery: Option<BatterySrc>,
    dpi: Option<DpiSensor>,
    rate: Option<ReportRate>,
    onboard: Option<Onboard>,
    /// UI に出す LED ゾーン数 (0x8070 があれば min(ゾーン数, 2)、無ければ 0)。
    leds: u8,
    caps: Capabilities,
}

impl Probed {
    fn button_count(&self) -> usize {
        self.onboard
            .as_ref()
            .map_or(0, |o| (o.desc.button_count as usize).min(MAX_BUTTONS))
    }
}

/// いま読み書きするプロファイル。
struct Active {
    /// getOnboardMode (1 = オンボード, 2 = ホスト)。
    mode: u8,
    /// ディレクトリ位置 (1 始まり、setCurrentProfile に渡す値)。
    position: u8,
    sector: u16,
    /// 書いてよいか (ディレクトリが未初期化で ROM を読んでいるときだけ false)。
    writable: bool,
    /// `Profiles::User` の何番目か (`ProfileState::active`)。
    list_index: usize,
}

/// 書き込んだ変更のうち、ホストモードで即時に送れる同等の設定。
enum Touch {
    /// DPI (値はアクティブにするスロット)。
    Dpi(u8),
    /// レポートレート。
    Rate,
    /// 即時の同等設定が無いもの (ボタン・ライティング)。
    Other,
}

// ==================================================================== ドライバ

pub struct HidppDriver {
    link: Link,
    info: Mutex<DeviceInfo>,
    conn: Mutex<Conn>,
    events: Events,
    detect_sink: DetectSink,
}

/// ドライバを作る。機能表の読み取りは 1 回だけ試す (寝ていても失敗にしない)。
pub fn open(
    dev: hidapi::HidDevice,
    mut info: DeviceInfo,
    events: Events,
    detect_sink: DetectSink,
) -> HubResult<HidppDriver> {
    let index = if info.transport == Transport::Wired {
        0xFF
    } else {
        1
    };
    // 確定前は registry の model を名乗る (detect_sink から復元された確定名は表示用に残す)。
    // 確定で model が変わると UI がセッションを開き直し、空だった caps を取り直す。
    if let Some(k) = registry::KNOWN
        .iter()
        .find(|k| k.vid == info.vid && k.pid == info.pid)
    {
        info.model = k.model.into();
    }
    info.supported = true;
    let d = HidppDriver {
        link: Link::new(dev, index),
        info: Mutex::new(info),
        conn: Mutex::new(Conn::Unprobed),
        events,
        detect_sink,
    };
    let _ = d.with_probed(|_| Ok(()));
    Ok(d)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl HidppDriver {
    fn wireless(&self) -> bool {
        self.link.index != 0xFF
    }

    fn emit_info(&self, i: DeviceInfo) {
        if let Some(ev) = &self.events {
            ev(HubEvent::Info(i.id.clone(), Box::new(i)));
        }
    }

    /// 休眠フラグ (無線のみ)。変わったときだけ UI に通知する。
    fn set_asleep(&self, asleep: bool) {
        let mut i = lock(&self.info);
        if i.transport != Transport::Wireless24G || i.asleep == asleep {
            return;
        }
        i.asleep = asleep;
        let info = i.clone();
        drop(i);
        self.emit_info(info);
    }

    // ---------------------------------------------------------------- 1 往復

    /// 1 往復 + 休眠判定。デバイスが何か返せば起きている、届かなければ寝ている。
    fn raw(&self, feat: u8, func: u8, params: &[u8]) -> Result<[u8; 16], LinkError> {
        self.observe(self.link.call(feat, func, params))
    }

    fn observe(&self, r: Result<[u8; 16], LinkError>) -> Result<[u8; 16], LinkError> {
        match &r {
            Ok(_) | Err(LinkError::Hidpp20 { .. }) => self.set_asleep(false),
            Err(LinkError::Timeout | LinkError::Hidpp10(_)) => self.set_asleep(true),
            Err(LinkError::Io(_)) => {}
        }
        r
    }

    fn hub_err(&self, e: LinkError) -> HubError {
        match e {
            LinkError::Timeout | LinkError::Hidpp10(_) if self.wireless() => {
                HubError::Protocol(ASLEEP.into())
            }
            e => e.into(),
        }
    }

    fn req(&self, feat: u8, func: u8, params: &[u8]) -> HubResult<[u8; 16]> {
        self.raw(feat, func, params).map_err(|e| self.hub_err(e))
    }

    /// 機能が無い/拒否された (HID++ 2.0 エラー) なら None。届かないときはエラー。
    fn opt(&self, feat: u8, func: u8, params: &[u8]) -> HubResult<Option<[u8; 16]>> {
        match self.raw(feat, func, params) {
            Ok(r) => Ok(Some(r)),
            Err(LinkError::Hidpp20 { .. }) => Ok(None),
            Err(e) => Err(self.hub_err(e)),
        }
    }

    // ---------------------------------------------------------------- 確定

    /// 未確定なら機能表を読んで確定し、`f` に渡す。
    fn with_probed<T>(&self, f: impl FnOnce(&Probed) -> HubResult<T>) -> HubResult<T> {
        let mut g = lock(&self.conn);
        if let Conn::Unprobed = *g {
            let p = self.probe()?;
            self.adopt(&p);
            *g = Conn::Ready(Box::new(p));
        }
        match &*g {
            Conn::Ready(p) => f(p),
            Conn::Unprobed => unreachable!("直前で確定済み"),
        }
    }

    /// 確定した名前/機種/FW を info へ反映し、Hub 側の記録と UI に知らせる。
    fn adopt(&self, p: &Probed) {
        let info = {
            let mut i = lock(&self.info);
            i.name = p.name.clone();
            i.model = format!("logi:{}", slug(&p.name));
            i.firmware = p.firmware.clone();
            i.asleep = false;
            i.supported = true;
            i.clone()
        };
        lock(&self.detect_sink).insert(info.id.0.clone(), (info.model.clone(), info.name.clone()));
        self.emit_info(info);
    }

    fn probe(&self) -> HubResult<Probed> {
        // Root.ping → プロトコル版 (HID++ 2.0 以上だけ扱う)。
        let ping = self.req(0, 1, &[0, 0, 0x5A])?;
        if ping[0] < 2 {
            return Err(HubError::Unsupported("HID++ 2.0 非対応のデバイス"));
        }
        let fs = self.req(0, 0, &feat::FEATURE_SET.to_be_bytes())?[0];
        if fs == 0 {
            return Err(HubError::Protocol(
                "FeatureSet (0x0001) がありません".into(),
            ));
        }
        let count = self.req(fs, 0, &[])?[0];
        let mut feats: BTreeMap<u16, u8> = BTreeMap::new();
        for i in 1..=count {
            let r = self.req(fs, 1, &[i])?;
            feats.entry(u16::from_be_bytes([r[0], r[1]])).or_insert(i);
        }
        let has = |id: u16| feats.get(&id).copied();

        let name = match has(feat::DEVICE_NAME) {
            Some(f) => self.read_name(f)?,
            None => None,
        }
        .unwrap_or_else(|| lock(&self.info).name.clone());
        let firmware = match has(feat::FW_VERSION) {
            Some(f) => self.read_firmware(f)?,
            None => None,
        };
        let battery = has(feat::UNIFIED_BATTERY)
            .map(BatterySrc::Unified)
            .or(has(feat::BATTERY_STATUS).map(BatterySrc::Status))
            .or(has(feat::BATTERY_VOLTAGE).map(BatterySrc::Voltage));
        let dpi = match has(feat::ADJUSTABLE_DPI) {
            Some(f) => self.opt(f, 1, &[0])?.and_then(|r| {
                parse_dpi_list(&r).map(|(min, max, step)| DpiSensor {
                    idx: f,
                    min,
                    max,
                    step,
                })
            }),
            None => None,
        };
        let rate = match has(feat::REPORT_RATE) {
            Some(f) => self.opt(f, 0, &[])?.map(|r| ReportRate {
                idx: f,
                ms: rate_list(r[0]),
            }),
            None => None,
        }
        .filter(|r| !r.ms.is_empty());
        let (onboard, buttons) = match has(feat::ONBOARD_PROFILES) {
            Some(f) => self.probe_onboard(f)?,
            None => (None, vec![]),
        };
        // ライティングはプロファイルに保存するので、オンボードがあるときだけ出す。
        let zones = match (has(feat::COLOR_LED_EFFECTS), &onboard) {
            (Some(f), Some(_)) => self.probe_zones(f)?,
            _ => vec![],
        };
        let caps = build_caps(
            dpi.as_ref(),
            rate.as_ref(),
            onboard.as_ref(),
            &buttons,
            &zones,
            battery.is_some(),
        );
        Ok(Probed {
            name,
            firmware,
            battery,
            dpi,
            rate,
            onboard,
            leds: zones.len() as u8,
            caps,
        })
    }

    /// DeviceName (0x0005): fn0 = 長さ、fn1(offset) = 16 B ずつ。
    fn read_name(&self, f: u8) -> HubResult<Option<String>> {
        let Some(r) = self.opt(f, 0, &[])? else {
            return Ok(None);
        };
        let len = r[0] as usize;
        let mut name = Vec::with_capacity(len);
        while name.len() < len {
            let Some(r) = self.opt(f, 1, &[name.len() as u8])? else {
                break;
            };
            let take = (len - name.len()).min(16);
            name.extend_from_slice(&r[..take]);
        }
        let s = String::from_utf8_lossy(&name)
            .trim_end_matches('\0')
            .trim()
            .to_string();
        Ok((!s.is_empty()).then_some(s))
    }

    /// DeviceFwVersion (0x0003): 最初の「本体アプリ」(type 0) を `MPM 15.02.B0026` の形で。
    fn read_firmware(&self, f: u8) -> HubResult<Option<String>> {
        let Some(r) = self.opt(f, 0, &[])? else {
            return Ok(None);
        };
        for e in 0..r[0] {
            if let Some(r) = self.opt(f, 1, &[e])? {
                if r[0] == 0 {
                    return Ok(Some(format_firmware(&r)));
                }
            }
        }
        Ok(None)
    }

    /// OnboardProfiles: 記述子 + ユーザーディレクトリ + ROM プロファイル (ボタン名用)。
    fn probe_onboard(&self, f: u8) -> HubResult<(Option<Onboard>, Vec<String>)> {
        let Some(desc) = self
            .opt(f, ob::GET_DESC, &[])?
            .and_then(|r| Desc::parse(&r))
        else {
            return Ok((None, vec![]));
        };
        if !desc.supported() {
            return Ok((None, vec![]));
        }
        let dir = self.read_sector_opt(f, USER_DIR, desc.sector_size)?;
        let profiles = match dir.and_then(|s| Directory::parse(&s, desc.profile_count as usize)) {
            Some(d) if !d.enabled().is_empty() => Profiles::User(d.enabled()),
            _ => Profiles::RomOnly,
        };
        let n = (desc.button_count as usize).min(MAX_BUTTONS);
        let defaults: Vec<ButtonAction> = match self
            .read_sector_opt(f, ROM_PROFILE, desc.sector_size)?
            .and_then(Profile::new)
        {
            Some(rom) => (0..n).map(|i| decode_binding(rom.button(i))).collect(),
            None => vec![ButtonAction::Disabled; n],
        };
        Ok((
            Some(Onboard {
                idx: f,
                desc,
                profiles,
            }),
            button_names(&defaults),
        ))
    }

    /// ColorLedEffects (0x8070): fn0 = ゾーン数、fn1(zone) = [index, location BE, …]。
    fn probe_zones(&self, f: u8) -> HubResult<Vec<String>> {
        let Some(r) = self.opt(f, 0, &[])? else {
            return Ok(vec![]);
        };
        let n = (r[0] as usize).min(MAX_LEDS);
        let mut names = Vec::with_capacity(n);
        for z in 0..n {
            let loc = self
                .opt(f, 1, &[z as u8])?
                .map_or(0, |r| u16::from_be_bytes([r[1], r[2]]));
            names.push(zone_name(z, loc));
        }
        Ok(names)
    }

    // ---------------------------------------------------------------- セクタ

    /// memoryRead (16 B ずつ)。最後の 1 片はセクタ末尾 16 B を読む (範囲外エラーを避ける)。
    fn read_sector_opt(&self, f: u8, sector: u16, size: u16) -> HubResult<Option<Vec<u8>>> {
        if size < 16 {
            return Ok(None);
        }
        let mut data = vec![0u8; size as usize];
        let mut off = 0u16;
        while off < size {
            let at = off.min(size - 16);
            let [sh, sl] = sector.to_be_bytes();
            let [oh, ol] = at.to_be_bytes();
            let Some(r) = self.opt(f, ob::MEM_READ, &[sh, sl, oh, ol])? else {
                return Ok(None);
            };
            data[at as usize..at as usize + 16].copy_from_slice(&r);
            off += 16;
        }
        Ok(Some(data))
    }

    fn read_sector(&self, f: u8, sector: u16, size: u16) -> HubResult<Vec<u8>> {
        self.read_sector_opt(f, sector, size)?.ok_or_else(|| {
            HubError::Protocol(format!("プロファイルセクタ {sector:#06x} を読めません"))
        })
    }

    /// セクタ 1 枚を書く: memoryAddrWrite → 16 B ずつ (最後は 0 埋め) → memoryWriteEnd。
    /// 各要求は送り直さない (memoryWrite は受理ごとに位置が進む)。途中で失敗したセクタは
    /// CRC が合わなくなり、次の書き込みが ROM を土台にセクタ全体を書き直して元に戻す (`load`)。
    fn write_sector(&self, on: &Onboard, sector: u16, p: &mut Profile) -> HubResult<()> {
        p.seal();
        let len = p.bytes.len() as u16;
        let [sh, sl] = sector.to_be_bytes();
        let [lh, ll] = len.to_be_bytes();
        let once = |func: u8, params: &[u8]| {
            self.observe(self.link.call_once(on.idx, func, params))
                .map_err(|e| self.hub_err(e))
        };
        once(ob::MEM_ADDR_WRITE, &[sh, sl, 0, 0, lh, ll])?;
        for chunk in p.bytes.chunks(16) {
            let mut b = [0u8; 16];
            b[..chunk.len()].copy_from_slice(chunk);
            once(ob::MEM_WRITE, &b)?;
        }
        once(ob::MEM_WRITE_END, &[])?;
        Ok(())
    }

    /// いまのモードと、読み書きするプロファイル (毎回実機から読む。キャッシュしない)。
    /// オンボードモードなら getCurrentProfile の位置、ホストモード (または 0) なら最初の有効な行。
    /// ユーザーセクタの CRC が壊れていれば (書き込みの中断など) マウスと同じく ROM プロファイルを
    /// 土台にし、書き込みは同じユーザーセクタへ行う — 次の保存でセクタ全体が正しく書き直される。
    /// ディレクトリ自体が未初期化 (`RomOnly`) なら ROM を読むだけで、書き込みは断る。
    fn load(&self, on: &Onboard) -> HubResult<(Active, Profile)> {
        let mode = self.req(on.idx, ob::GET_MODE, &[])?[0];
        let size = on.desc.sector_size;
        let rom = || -> HubResult<Profile> {
            Profile::new(self.read_sector(on.idx, ROM_PROFILE, size)?)
                .ok_or_else(|| HubError::Protocol("ROM プロファイルが短すぎます".into()))
        };
        let Profiles::User(list) = &on.profiles else {
            let a = Active {
                mode,
                position: 1,
                sector: ROM_PROFILE,
                writable: false,
                list_index: 0,
            };
            return Ok((a, rom()?));
        };
        let cur = if mode == ob::MODE_ONBOARD {
            self.req(on.idx, ob::GET_PROFILE, &[])?[1]
        } else {
            0
        };
        let list_index = list.iter().position(|e| e.position == cur).unwrap_or(0);
        let e = list[list_index];
        let prof = match Profile::new(self.read_sector(on.idx, e.sector, size)?) {
            Some(p) if p.crc_ok() => p,
            _ => rom()?,
        };
        let a = Active {
            mode,
            position: e.position,
            sector: e.sector,
            writable: true,
            list_index,
        };
        Ok((a, prof))
    }

    /// 現在のプロファイルを読み、`edit` で書き換えて保存し、動作に反映する。
    fn edit(
        &self,
        p: &Probed,
        edit: impl FnOnce(&mut Profile) -> HubResult<Touch>,
    ) -> HubResult<()> {
        let on = p
            .onboard
            .as_ref()
            .ok_or(HubError::Unsupported("オンボードプロファイル"))?;
        let (act, mut prof) = self.load(on)?;
        if !act.writable {
            return Err(HubError::Unsupported(UNINITIALIZED));
        }
        // 再読込で戻らないよう、書く前の DPI スロットを覚えておく。
        let slot_before = self
            .opt(on.idx, ob::GET_DPI_INDEX, &[])?
            .map_or(prof.default_stage(), |r| r[0]);
        let touch = edit(&mut prof)?;
        self.write_sector(on, act.sector, &mut prof)?;
        self.make_live(p, on, &act, &prof, touch, slot_before)
    }

    /// 書いたプロファイルを今の動作に反映する。再読込 (setCurrentProfile) が本当に要るかは
    /// 実機 E2E で確かめる — 変えるならここ 1 か所。
    fn make_live(
        &self,
        p: &Probed,
        on: &Onboard,
        act: &Active,
        prof: &Profile,
        touch: Touch,
        slot_before: u8,
    ) -> HubResult<()> {
        if act.mode == ob::MODE_ONBOARD {
            let slot = match touch {
                Touch::Dpi(s) => s,
                _ => slot_before,
            };
            self.req(on.idx, ob::SET_PROFILE, &[0, act.position])?;
            self.req(on.idx, ob::SET_DPI_INDEX, &[slot])?;
            return Ok(());
        }
        // ホストモード: プロファイルは使われていない。即時に効く同等の設定だけ送り、
        // 失敗は無視する (保存は済んでいる)。
        match touch {
            Touch::Dpi(s) => {
                if let (Some(d), Some(&dpi)) = (&p.dpi, prof.dpi_slots().get(s as usize)) {
                    if dpi != 0 && dpi != 0xFFFF {
                        let [hi, lo] = dpi.to_be_bytes();
                        let _ = self.req(d.idx, 3, &[0, hi, lo]);
                    }
                }
            }
            Touch::Rate => {
                if let Some(r) = &p.rate {
                    let _ = self.req(r.idx, 2, &[prof.report_rate_ms()]);
                }
            }
            Touch::Other => {}
        }
        Ok(())
    }

    fn read_battery(&self, src: BatterySrc) -> HubResult<Battery> {
        Ok(match src {
            // UnifiedBattery getStatus: [残量 %, level, 充電状態, 外部電源]。1/2 = 充電中。
            BatterySrc::Unified(f) => {
                let r = self.req(f, 1, &[])?;
                Battery {
                    percent: Some(r[0].min(100)),
                    charging: matches!(r[2], 1 | 2),
                }
            }
            // BatteryStatus: [残量 %, 次の段階, 状態]。1/2/4 = 充電中。
            BatterySrc::Status(f) => {
                let r = self.req(f, 0, &[])?;
                Battery {
                    percent: (r[0] != 0).then_some(r[0].min(100)),
                    charging: matches!(r[2], 1 | 2 | 4),
                }
            }
            // BatteryVoltage: [mV BE, flags]。flags bit7 = 充電中。
            BatterySrc::Voltage(f) => {
                let r = self.req(f, 0, &[])?;
                Battery {
                    percent: Some(voltage_percent(u16::from_be_bytes([r[0], r[1]]))),
                    charging: r[2] & 0x80 != 0,
                }
            }
        })
    }
}

impl DeviceDriver for HidppDriver {
    fn info(&self) -> DeviceInfo {
        if let Ok(b) = self.battery() {
            lock(&self.info).battery = Some(b);
        }
        lock(&self.info).clone()
    }

    fn caps(&self) -> Capabilities {
        match &*lock(&self.conn) {
            Conn::Ready(p) => p.caps.clone(),
            Conn::Unprobed => Capabilities::empty(),
        }
    }

    fn read(&self) -> HubResult<DeviceState> {
        self.with_probed(|p| {
            let mut st = DeviceState {
                profile: ProfileState::default(),
                settings: BTreeMap::new(),
                mouse: None,
                keyboard: None,
                lighting: BTreeMap::new(),
                peq: None,
            };
            let Some(on) = &p.onboard else {
                return Ok(st);
            };
            let (act, prof) = self.load(on)?;
            st.settings.insert(
                onboard_mode::ID.into(),
                SettingValue::Choice(act.mode as i64),
            );
            // 対応表に無い値 (未初期化の 0xFF 等) は入れない — UI はその行を無効表示する。
            let ms = prof.report_rate_ms();
            if p.rate.as_ref().is_some_and(|r| r.ms.contains(&ms)) {
                st.settings
                    .insert("polling".into(), SettingValue::Choice(1000 / ms as i64));
            }
            if p.dpi.is_some() {
                let stages = prof.stages();
                let slot = self
                    .opt(on.idx, ob::GET_DPI_INDEX, &[])?
                    .map_or(prof.default_stage(), |r| r[0]) as usize;
                let active = stages
                    .iter()
                    .position(|(s, _)| *s == slot)
                    .unwrap_or(slot.min(stages.len().saturating_sub(1)));
                st.mouse = Some(MouseState {
                    stages: stages
                        .iter()
                        .map(|&(_, dpi)| DpiStage {
                            x: dpi,
                            y: None,
                            color: Rgb::default(),
                            enabled: true,
                        })
                        .collect(),
                    active_stage: active,
                    buttons: (0..p.button_count())
                        .map(|i| decode_binding(prof.button(i)))
                        .collect(),
                    macros: vec![],
                    adaptive: None,
                });
            }
            if p.caps.profiles.is_some() {
                st.profile.active = act.list_index as u8;
            }
            for z in 0..p.leds {
                st.lighting.insert(z, decode_led(&prof.led(z as usize)));
            }
            Ok(st)
        })
    }

    fn apply(&self, change: &Change) -> HubResult<()> {
        self.with_probed(|p| match change {
            Change::Setting { id, value } => match id.as_str() {
                "polling" => {
                    let r = p
                        .rate
                        .as_ref()
                        .ok_or(HubError::Unsupported("ポーリングレート"))?;
                    let hz = value.as_choice();
                    let ms =
                        r.ms.iter()
                            .copied()
                            .find(|&ms| 1000 / ms as i64 == hz)
                            .ok_or_else(|| HubError::Invalid(format!("ポーリングレート {hz}Hz")))?;
                    self.edit(p, |prof| {
                        prof.set_report_rate_ms(ms);
                        Ok(Touch::Rate)
                    })
                }
                onboard_mode::ID => {
                    let on = p
                        .onboard
                        .as_ref()
                        .ok_or(HubError::Unsupported("オンボードプロファイル"))?;
                    let mode = match value.as_choice() {
                        1 => ob::MODE_ONBOARD,
                        2 => ob::MODE_HOST,
                        v => return Err(HubError::Invalid(format!("保存先 {v}"))),
                    };
                    self.req(on.idx, ob::SET_MODE, &[mode]).map(drop)
                }
                _ => Err(HubError::Unsupported("この設定 (Logicool)")),
            },
            Change::DpiStages { stages, active } => {
                let d = p.dpi.as_ref().ok_or(HubError::Unsupported("DPI"))?;
                let dpis: Vec<u32> = stages.iter().map(|s| s.x).collect();
                if let Some(bad) = dpis
                    .iter()
                    .find(|&&v| v < d.min || v > d.max || (v - d.min) % d.step != 0)
                {
                    return Err(HubError::Invalid(format!(
                        "DPI {bad} ({}–{}、{} 刻み)",
                        d.min, d.max, d.step
                    )));
                }
                let a = (*active).min(dpis.len().saturating_sub(1)) as u8;
                self.edit(p, |prof| {
                    prof.set_stages(&dpis)?;
                    prof.set_default_stage(a);
                    Ok(Touch::Dpi(a))
                })
            }
            Change::ActiveStage(a) => self.edit(p, |prof| {
                let (slot, _) = *prof
                    .stages()
                    .get(*a)
                    .ok_or_else(|| HubError::Invalid(format!("DPI ステージ {a}")))?;
                prof.set_default_stage(slot as u8);
                Ok(Touch::Dpi(slot as u8))
            }),
            Change::Button { slot, action } => {
                if *slot >= p.button_count() {
                    return Err(HubError::Invalid(format!("ボタン {slot}")));
                }
                let b = encode_binding(action)?;
                self.edit(p, |prof| {
                    prof.set_button(*slot, b);
                    Ok(Touch::Other)
                })
            }
            Change::Lighting { area, state } => {
                if *area >= p.leds {
                    return Err(HubError::Invalid(format!("ライト {area}")));
                }
                self.edit(p, |prof| {
                    let led = encode_led(&prof.led(*area as usize), state)?;
                    prof.set_led(*area as usize, led);
                    Ok(Touch::Other)
                })
            }
            Change::Profile(i) => {
                let on = p
                    .onboard
                    .as_ref()
                    .ok_or(HubError::Unsupported("オンボードプロファイル"))?;
                let Profiles::User(list) = &on.profiles else {
                    return Err(HubError::Unsupported(UNINITIALIZED));
                };
                let e = list
                    .get(*i as usize)
                    .ok_or_else(|| HubError::Invalid(format!("プロファイル {i}")))?;
                self.req(on.idx, ob::SET_PROFILE, &[0, e.position])
                    .map(drop)
            }
            _ => Err(HubError::Unsupported("この変更 (Logicool)")),
        })
    }

    fn battery(&self) -> HubResult<Battery> {
        self.with_probed(|p| match p.battery {
            Some(src) => self.read_battery(src),
            None => Err(HubError::Unsupported("battery")),
        })
    }
}

// ==================================================================== 純関数 (caps・表示)

/// 0x2201 getSensorDpiList の params → (min, max, step)。
/// 値は BE u16 の列で 0 終端。0xE000 以上は「前後の値の間を step 刻み」の印。
fn parse_dpi_list(p: &[u8; 16]) -> Option<(u32, u32, u32)> {
    let mut vals = Vec::new();
    let mut step = None;
    let mut i = 1;
    while i + 1 < p.len() {
        let v = u16::from_be_bytes([p[i], p[i + 1]]);
        if v == 0 {
            break;
        }
        if v >= 0xE000 {
            step = Some((v - 0xE000) as u32);
        } else {
            vals.push(v as u32);
        }
        i += 2;
    }
    let min = *vals.iter().min()?;
    let max = *vals.iter().max()?;
    let step = step.filter(|&s| s > 0).unwrap_or_else(|| {
        vals.windows(2)
            .map(|w| w[1].abs_diff(w[0]))
            .filter(|&d| d > 0)
            .min()
            .unwrap_or(1)
    });
    Some((min, max, step))
}

/// 0x8060 getReportRateList のビットマスク → 対応 ms (bit n = n+1 ms)。
fn rate_list(mask: u8) -> Vec<u8> {
    (0..8u8)
        .filter(|n| mask & (1 << n) != 0)
        .map(|n| n + 1)
        .collect()
}

/// `00 4d 50 4d 15 02 00 26 …` → `MPM 15.02.B0026`。
fn format_firmware(r: &[u8; 16]) -> String {
    let prefix: String = r[1..4]
        .iter()
        .filter(|b| b.is_ascii_graphic())
        .map(|&b| b as char)
        .collect();
    let ver = format!(
        "{:02X}.{:02X}.B{:04X}",
        r[4],
        r[5],
        u16::from_be_bytes([r[6], r[7]])
    );
    if prefix.is_empty() {
        ver
    } else {
        format!("{prefix} {ver}")
    }
}

/// 電圧 → 残量 %。Solaar (lib/logitech_receiver/hidpp20.py の
/// estimate_battery_level_percentage) と同じ放電カーブを線形補間する。
const VOLTAGE_CURVE: &[(u16, u8)] = &[
    (4186, 100),
    (4067, 90),
    (3989, 80),
    (3922, 70),
    (3859, 60),
    (3811, 50),
    (3778, 40),
    (3751, 30),
    (3717, 20),
    (3671, 10),
    (3646, 5),
    (3579, 2),
    (3500, 0),
];

fn voltage_percent(mv: u16) -> u8 {
    let (top, bottom) = (VOLTAGE_CURVE[0], VOLTAGE_CURVE[VOLTAGE_CURVE.len() - 1]);
    if mv >= top.0 {
        return top.1;
    }
    for w in VOLTAGE_CURVE.windows(2) {
        let ((hi_mv, hi_p), (lo_mv, lo_p)) = (w[0], w[1]);
        if mv >= lo_mv {
            let span = (hi_mv - lo_mv) as u32;
            let add = ((mv - lo_mv) as u32 * (hi_p - lo_p) as u32 + span / 2) / span;
            return lo_p + add as u8;
        }
    }
    bottom.1
}

/// `G Pro Wireless Gaming Mouse` → `g-pro-wireless-gaming-mouse`。
fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    s.trim_end_matches('-').to_string()
}

/// ROM プロファイルの初期割当からボタン名を付ける (重複は「 2」「 3」…)。
fn button_names(defaults: &[ButtonAction]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    defaults
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let base = match a {
                ButtonAction::Mouse(MouseFn::Left) => "左ボタン".to_string(),
                ButtonAction::Mouse(MouseFn::Right) => "右ボタン".to_string(),
                ButtonAction::Mouse(MouseFn::Middle) => "ホイールクリック".to_string(),
                ButtonAction::Mouse(MouseFn::Back) => "戻るボタン".to_string(),
                ButtonAction::Mouse(MouseFn::Forward) => "進むボタン".to_string(),
                ButtonAction::Dpi(DpiFn::Cycle) => "DPI ボタン".to_string(),
                _ => format!("ボタン {}", i + 1),
            };
            let n = seen.entry(base.clone()).or_insert(0);
            *n += 1;
            if *n == 1 {
                base
            } else {
                format!("{base} {n}")
            }
        })
        .collect()
}

/// 0x8070 のゾーン位置 (1 = primary, 2 = logo) → 表示名。
fn zone_name(i: usize, location: u16) -> String {
    match location {
        1 => "メイン".into(),
        2 => "ロゴ".into(),
        _ => format!("ライト {}", i + 1),
    }
}

fn build_caps(
    dpi: Option<&DpiSensor>,
    rate: Option<&ReportRate>,
    onboard: Option<&Onboard>,
    buttons: &[String],
    zones: &[String],
    battery: bool,
) -> Capabilities {
    use section::*;
    let mut c = Capabilities::empty();
    c.battery = battery;
    let Some(on) = onboard else {
        return c;
    };
    if let Some(r) = rate {
        let mut hz: Vec<i64> = r.ms.iter().map(|&ms| 1000 / ms as i64).collect();
        hz.sort_unstable();
        hz.dedup();
        let opts = hz
            .iter()
            .map(|&h| {
                let label = if h >= 1000 && h % 1000 == 0 {
                    format!("{}K", h / 1000)
                } else {
                    h.to_string()
                };
                ChoiceOpt::new(h, label)
            })
            .collect();
        c.settings.push(
            SettingSpec::choice("polling", PERFORMANCE, "ポーリングレート", opts)
                .help("マウスの報告頻度 (Hz)。オンボードプロファイルに保存します"),
        );
    }
    c.settings.push(
        SettingSpec::choice(
            onboard_mode::ID,
            SYSTEM,
            "設定の保存先",
            vec![
                ChoiceOpt::new(ob::MODE_ONBOARD as i64, "オンボード (本体に保存)"),
                ChoiceOpt::new(ob::MODE_HOST as i64, "ホスト (ソフトが制御)"),
            ],
        )
        .help(
            "このアプリの設定はマウス本体のプロファイルに保存され、オンボードのときに効きます。\
             G HUB は起動中マウスをホストに切り替えます",
        ),
    );
    if let Some(d) = dpi {
        c.mouse = Some(MouseCaps {
            dpi_min: d.min,
            dpi_max: d.max,
            dpi_step: d.step,
            min_stages: 1,
            max_stages: profile::DPI_SLOTS,
            xy_split: false,
            stage_colors: false,
            stage_toggle: false,
            buttons: buttons
                .iter()
                .map(|n| ButtonSlot { name: n.clone() })
                .collect(),
            button_kinds: vec![
                ButtonActionKind::Disabled,
                ButtonActionKind::Mouse,
                ButtonActionKind::Dpi,
                ButtonActionKind::Key,
                ButtonActionKind::Media,
                ButtonActionKind::ProfileCycle,
            ],
            require_left_click: true,
            macros: None,
            live_buttons: vec![],
            adaptive_dpi: None,
        });
    }
    if let Profiles::User(list) = &on.profiles {
        if list.len() > 1 {
            c.profiles = Some(ProfileCaps {
                count: list.len() as u8,
                renamable: false,
            });
        }
    }
    c.lighting = zones
        .iter()
        .enumerate()
        .map(|(i, name)| LightArea {
            id: i as u8,
            name: name.clone(),
            effects: vec![
                LightEffect::new(profile::led_mode::FIXED, "固定色")
                    .color()
                    .still(),
                LightEffect::new(profile::led_mode::CYCLE, "カラーサイクル"),
                LightEffect::new(profile::led_mode::BREATHING, "呼吸").color(),
            ],
            brightness_max: 100,
            speed_max: profile::SPEED_MAX,
            directions: vec![],
            switchable: true,
            zones: vec![],
            per_key: false,
            direct_drive: false,
            live_readback: false,
        })
        .collect();
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpro_onboard(enabled: usize) -> Onboard {
        Onboard {
            idx: 9,
            desc: Desc::parse(&[
                0x01, 0x03, 0x01, 0x05, 0x01, 0x08, 0x10, 0x00, 0xff, 0x0a, 0x04,
            ])
            .unwrap(),
            profiles: Profiles::User(
                (1..=enabled as u8)
                    .map(|i| DirEntry {
                        position: i,
                        sector: i as u16,
                        enabled: true,
                    })
                    .collect(),
            ),
        }
    }

    #[test]
    fn measured_replies_decode() {
        let mut dpi = [0u8; 16];
        dpi[..7].copy_from_slice(&[0x00, 0x00, 0x64, 0xe0, 0x32, 0x64, 0x00]);
        assert_eq!(parse_dpi_list(&dpi), Some((100, 25600, 50)));
        assert_eq!(rate_list(0x8b), vec![1, 2, 4, 8]);
        let mut fw = [0u8; 16];
        fw[..8].copy_from_slice(&[0x00, 0x4d, 0x50, 0x4d, 0x15, 0x02, 0x00, 0x26]);
        assert_eq!(format_firmware(&fw), "MPM 15.02.B0026");
        assert_eq!(
            slug("G Pro Wireless Gaming Mouse"),
            "g-pro-wireless-gaming-mouse"
        );
    }

    #[test]
    fn voltage_curve() {
        assert_eq!(voltage_percent(3914), 69);
        assert_eq!(voltage_percent(4186), 100);
        assert_eq!(voltage_percent(4300), 100);
        assert_eq!(voltage_percent(3500), 0);
        assert_eq!(voltage_percent(3000), 0);
        assert_eq!(voltage_percent(3922), 70);
    }

    #[test]
    fn button_names_from_rom_defaults() {
        let p = Profile::new(profile::tests::fixture()).unwrap();
        let d: Vec<ButtonAction> = (0..8).map(|i| decode_binding(p.button(i))).collect();
        assert_eq!(
            button_names(&d),
            [
                "左ボタン",
                "右ボタン",
                "ホイールクリック",
                "戻るボタン",
                "進むボタン",
                "DPI ボタン",
                "戻るボタン 2",
                "進むボタン 2"
            ]
        );
        assert_eq!(
            button_names(&[ButtonAction::Disabled]),
            vec!["ボタン 1".to_string()]
        );
    }

    #[test]
    fn caps_declare_only_what_the_device_has() {
        let dpi = DpiSensor {
            idx: 12,
            min: 100,
            max: 25600,
            step: 50,
        };
        let rate = ReportRate {
            idx: 11,
            ms: rate_list(0x8b),
        };
        let on = gpro_onboard(1);
        let names = vec!["左ボタン".to_string(); 8];
        let zones = vec![zone_name(0, 1), zone_name(1, 2)];
        let c = build_caps(Some(&dpi), Some(&rate), Some(&on), &names, &zones, true);
        let SettingKind::Choice { options } = &c.setting("polling").unwrap().kind else {
            panic!("polling は選択肢");
        };
        let hz: Vec<i64> = options.iter().map(|o| o.value).collect();
        assert_eq!(hz, vec![125, 250, 500, 1000]);
        assert!(c.setting(onboard_mode::ID).is_some());
        let m = c.mouse.as_ref().unwrap();
        assert_eq!(
            (m.dpi_min, m.dpi_max, m.dpi_step, m.max_stages),
            (100, 25600, 50, 5)
        );
        assert_eq!(m.buttons.len(), 8);
        assert!(
            c.profiles.is_none(),
            "有効なプロファイルが 1 枚なら切替を出さない"
        );
        assert_eq!(c.lighting.len(), 2);
        assert_eq!(c.lighting[1].name, "ロゴ");
        assert!(c.battery);

        let c = build_caps(
            Some(&dpi),
            Some(&rate),
            Some(&gpro_onboard(3)),
            &names,
            &[],
            true,
        );
        assert_eq!(c.profiles.as_ref().map(|p| p.count), Some(3));
        assert!(c.lighting.is_empty());

        // オンボードプロファイルが無ければ保存先が無いので設定は出さない。
        let c = build_caps(Some(&dpi), Some(&rate), None, &names, &zones, false);
        assert!(c.settings.is_empty() && c.mouse.is_none() && c.lighting.is_empty());
    }
}
