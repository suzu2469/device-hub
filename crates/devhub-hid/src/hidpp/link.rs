//! HID++ 2.0 の 1 往復。FF00:02 (long report 0x11、20 B) を 1 本だけ開いて話す。
//!
//! 同じコレクションの入力は開いている**全ハンドル**に届く (G HUB も同じ受信機を開いている)。
//! 応答は device index + feature index + (function << 4 | software id) で照合し、
//! 通知 (sw id 0) や他アプリ (別の sw id) の応答は読み捨てる。

use devhub_core::backend::HubError;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// このアプリの software id (1..=15 のうち G HUB / Solaar と被りにくい値)。
pub const SW_ID: u8 = 0x0D;
const REPORT_SHORT: u8 = 0x10;
const REPORT_LONG: u8 = 0x11;
const LONG_LEN: usize = 20;
/// 1 回の要求で応答を待つ時間。タイムアウトしたら 1 回だけ送り直す。
const TIMEOUT: Duration = Duration::from_millis(600);

/// 1 往復の失敗理由。ドライバが接続方式に応じて `HubError` に直す。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// 照合する応答が来なかった (600 ms × 2 回)。
    Timeout,
    /// 受信機が HID++ 1.0 エラー (0x8F) で返した — ペア先に届かない等。
    Hidpp10(u8),
    /// デバイスが HID++ 2.0 エラー (0xFF) で返した。
    Hidpp20 {
        code: u8,
        feat: u8,
        func: u8,
    },
    Io(String),
}

/// HID++ 2.0 エラーコードの名前。
pub fn hidpp20_error_name(code: u8) -> &'static str {
    match code {
        0 => "NoError",
        1 => "Unknown",
        2 => "InvalidArgument",
        3 => "OutOfRange",
        4 => "HardwareError",
        5 => "LogitechInternal",
        6 => "InvalidFeatureIndex",
        7 => "InvalidFunctionId",
        8 => "Busy",
        9 => "Unsupported",
        _ => "?",
    }
}

impl From<LinkError> for HubError {
    fn from(e: LinkError) -> Self {
        match e {
            LinkError::Timeout => HubError::Protocol("HID++ の応答がありません".into()),
            LinkError::Hidpp10(c) => HubError::Protocol(format!(
                "HID++ 1.0 エラー {c:#04x} (HID++ 2.0 の要求が届きません)"
            )),
            LinkError::Hidpp20 { code, feat, func } => HubError::Protocol(format!(
                "HID++ エラー {} (feature {feat:#04x} fn {func})",
                hidpp20_error_name(code)
            )),
            LinkError::Io(s) => HubError::Io(s),
        }
    }
}

/// HID++ の通信路 (ハンドル 1 本 + device index)。
pub struct Link {
    dev: Mutex<hidapi::HidDevice>,
    /// 有線は 0xFF、LIGHTSPEED 受信機の先は 1。
    pub index: u8,
}

impl Link {
    pub fn new(dev: hidapi::HidDevice, index: u8) -> Self {
        dev.set_blocking_mode(false).ok();
        Self {
            dev: Mutex::new(dev),
            index,
        }
    }

    /// `feat` (feature index) の関数 `func` を呼び、応答の params 16 B を返す。
    /// タイムアウトしたら 1 回だけ送り直す — 何度送っても結果が同じ要求 (読み取り・設定値の上書き) 専用。
    pub fn call(&self, feat: u8, func: u8, params: &[u8]) -> Result<[u8; 16], LinkError> {
        self.exchange(feat, func, params, 2)
    }

    /// 送り直さない 1 往復。memoryWrite のように受理されるたびに書き込み位置が進む要求用
    /// (応答だけ失われたときに送り直すと 16 B ずれて書かれる)。
    pub fn call_once(&self, feat: u8, func: u8, params: &[u8]) -> Result<[u8; 16], LinkError> {
        self.exchange(feat, func, params, 1)
    }

    fn exchange(
        &self,
        feat: u8,
        func: u8,
        params: &[u8],
        attempts: usize,
    ) -> Result<[u8; 16], LinkError> {
        let req = request(self.index, feat, func, params);
        let dev = self.dev.lock().unwrap_or_else(|p| p.into_inner());
        for _ in 0..attempts {
            drain(&dev);
            dev.write(&req)
                .map_err(|e| LinkError::Io(format!("hidpp write: {e}")))?;
            let deadline = Instant::now() + TIMEOUT;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                let mut buf = [0u8; 64];
                let n = dev
                    .read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32)
                    .map_err(|e| LinkError::Io(format!("hidpp read: {e}")))?;
                if let Some(r) = match_reply(&buf[..n], &req) {
                    return r;
                }
            }
        }
        Err(LinkError::Timeout)
    }
}

/// 要求フレーム (long report)。
fn request(index: u8, feat: u8, func: u8, params: &[u8]) -> [u8; LONG_LEN] {
    let mut f = [0u8; LONG_LEN];
    f[0] = REPORT_LONG;
    f[1] = index;
    f[2] = feat;
    f[3] = (func << 4) | SW_ID;
    let n = params.len().min(16);
    f[4..4 + n].copy_from_slice(&params[..n]);
    f
}

/// 送る前に溜まっている入力を捨てる — 前回タイムアウトした要求の遅れた応答を
/// 次の (同じ feature/fn の) 要求の応答と取り違えないため。
fn drain(dev: &hidapi::HidDevice) {
    let mut buf = [0u8; 64];
    for _ in 0..64 {
        match dev.read_timeout(&mut buf, 0) {
            Ok(n) if n > 0 => continue,
            _ => break,
        }
    }
}

/// 受信フレームが `req` への応答なら結果を返す。無関係なフレームは None。
fn match_reply(frame: &[u8], req: &[u8; LONG_LEN]) -> Option<Result<[u8; 16], LinkError>> {
    if frame.len() < 7 || frame[1] != req[1] {
        return None;
    }
    let (feat, fsw) = (req[2], req[3]);
    let err20 = |code| {
        Some(Err(LinkError::Hidpp20 {
            code,
            feat,
            func: fsw >> 4,
        }))
    };
    match frame[0] {
        REPORT_LONG if frame.len() >= LONG_LEN => {
            if frame[2] == feat && frame[3] == fsw {
                let mut out = [0u8; 16];
                out.copy_from_slice(&frame[4..LONG_LEN]);
                Some(Ok(out))
            } else if frame[2] == 0xFF && frame[3] == feat && frame[4] == fsw {
                err20(frame[5])
            } else {
                None
            }
        }
        REPORT_SHORT => {
            if frame[2] == 0x8F && frame[3] == feat && frame[4] == fsw {
                Some(Err(LinkError::Hidpp10(frame[5])))
            } else if frame[2] == 0xFF && frame[3] == feat && frame[4] == fsw {
                err20(frame[5])
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long(b: &[u8]) -> Vec<u8> {
        let mut f = b.to_vec();
        f.resize(LONG_LEN, 0);
        f
    }

    #[test]
    fn request_frame_layout() {
        let r = request(1, 9, 5, &[0, 1, 0, 0x10]);
        assert_eq!(&r[..8], &[0x11, 0x01, 0x09, 0x5D, 0x00, 0x01, 0x00, 0x10]);
        assert_eq!(r.len(), 20);
    }

    #[test]
    fn reply_matching() {
        let req = request(1, 6, 0, &[]);
        // 実機の 0x1001 応答: 3914 mV。
        let ok = long(&[0x11, 0x01, 0x06, 0x0D, 0x0f, 0x4a, 0x00]);
        let r = match_reply(&ok, &req).unwrap().unwrap();
        assert_eq!(&r[..3], &[0x0f, 0x4a, 0x00]);
        // 他アプリ (sw id 0x01) の同じ要求への応答・通知 (sw 0)・別 device index は読み捨てる。
        assert!(match_reply(&long(&[0x11, 0x01, 0x06, 0x01, 1, 2]), &req).is_none());
        assert!(match_reply(&long(&[0x11, 0x01, 0x04, 0x00, 1, 2]), &req).is_none());
        assert!(match_reply(&long(&[0x11, 0x02, 0x06, 0x0D, 1, 2]), &req).is_none());
        // HID++ 2.0 エラー。
        let e = long(&[0x11, 0x01, 0xFF, 0x06, 0x0D, 0x02]);
        assert_eq!(
            match_reply(&e, &req).unwrap(),
            Err(LinkError::Hidpp20 {
                code: 2,
                feat: 6,
                func: 0
            })
        );
        // 受信機の HID++ 1.0 エラー (short report)。
        let e10 = [0x10, 0x01, 0x8F, 0x06, 0x0D, 0x09, 0x00];
        assert_eq!(
            match_reply(&e10, &req).unwrap(),
            Err(LinkError::Hidpp10(0x09))
        );
    }
}
