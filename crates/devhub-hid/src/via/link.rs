//! VIA の 32 B 生 HID 1 往復 (QMK raw HID: usage page FF60 / usage 61、`RAW_EPSIZE` = 32)。
//!
//! 応答は要求バッファをそのまま返し、値の部分だけ書き換えたもの。未対応のコマンドや値は
//! 先頭バイトが 0xFF (`id_unhandled`) になって返る。同じ IF を VIA (ブラウザ) などが
//! 開いていると、その応答もこちらに届くので、コマンド id と宛先 (offset・層・チャネル等)
//! の一致で照合し、無関係な応答は読み捨てる。
//!
//! VIA の要求はどれも絶対位置の読み書きなので、応答が来なければ 1 回だけ送り直してよい
//! (同じ値を同じ場所に書くだけ)。

use devhub_core::backend::HubError;
use std::time::{Duration, Instant};

pub const REPORT_LEN: usize = 32;
pub type Report = [u8; REPORT_LEN];
/// get/set buffer 1 回で運べるデータ量 (32 − コマンド 1 − offset 2 − size 1)。
pub const CHUNK: usize = 28;
const TIMEOUT: Duration = Duration::from_millis(500);

/// VIA のコマンド id。初期化系 (0x06 キーマップ初期化・0x0A EEPROM 初期化・
/// 0x0B ブートローダー・0x10 マクロ初期化) とキーマップ一括書き込み (0x13) は
/// 送らないので定義しない。
pub mod cmd {
    pub const GET_PROTOCOL_VERSION: u8 = 0x01;
    pub const GET_KEYBOARD_VALUE: u8 = 0x02;
    pub const SET_KEYCODE: u8 = 0x05;
    pub const CUSTOM_SET_VALUE: u8 = 0x07;
    pub const CUSTOM_GET_VALUE: u8 = 0x08;
    pub const CUSTOM_SAVE: u8 = 0x09;
    pub const MACRO_GET_COUNT: u8 = 0x0C;
    pub const MACRO_GET_BUFFER_SIZE: u8 = 0x0D;
    pub const MACRO_GET_BUFFER: u8 = 0x0E;
    pub const MACRO_SET_BUFFER: u8 = 0x0F;
    pub const GET_LAYER_COUNT: u8 = 0x11;
    pub const KEYMAP_GET_BUFFER: u8 = 0x12;
    /// 応答の先頭がこれなら「未対応」。
    pub const UNHANDLED: u8 = 0xFF;
}

/// キーボード値 (コマンド 0x02 の第 1 引数)。
pub mod kbval {
    /// `VIA_FIRMWARE_VERSION` (u32、プロトコル 11 以降)。
    pub const FIRMWARE_VERSION: u8 = 0x04;
    /// QMK のキーコード版 (BCD、プロトコル 13 以降)。
    pub const KEYCODES_VERSION: u8 = 0x06;
}

/// RGB Matrix のカスタム値 (`id_qmk_rgb_matrix_channel`)。
pub mod rgb {
    pub const CHANNEL: u8 = 3;
    /// 0–255 (ファームが最大輝度に合わせて縮める)。
    pub const BRIGHTNESS: u8 = 1;
    /// 0 = 消灯、1 以降 = 有効にしたエフェクトの番号。
    pub const EFFECT: u8 = 2;
    pub const SPEED: u8 = 3;
    /// 2 B: 色相・彩度 (明度は BRIGHTNESS)。
    pub const COLOR: u8 = 4;
}

/// 生 HID の送受信口。実機は `Hid` (hidapi)、テストは `fake::FakeVia`。
pub trait RawHid: Send {
    /// 32 B を 1 レポートとして送る。
    fn send(&mut self, report: &Report) -> Result<(), String>;
    /// `timeout_ms` 以内の 1 レポート。来なければ `Ok(None)`。
    fn recv(&mut self, timeout_ms: i32) -> Result<Option<Report>, String>;
}

/// hidapi の 1 ハンドル。VIA の IF は report ID を持たないので、write は先頭に 0 を
/// 置いた 33 B、read は 32 B のデータそのもの。
pub struct Hid(hidapi::HidDevice);

impl Hid {
    pub fn new(dev: hidapi::HidDevice) -> Self {
        Self(dev)
    }
}

impl RawHid for Hid {
    fn send(&mut self, report: &Report) -> Result<(), String> {
        let mut buf = [0u8; REPORT_LEN + 1];
        buf[1..].copy_from_slice(report);
        self.0
            .write(&buf)
            .map(|_| ())
            .map_err(|e| format!("hid write: {e}"))
    }

    fn recv(&mut self, timeout_ms: i32) -> Result<Option<Report>, String> {
        let mut buf = [0u8; 64];
        let n = self
            .0
            .read_timeout(&mut buf, timeout_ms)
            .map_err(|e| format!("hid read: {e}"))?;
        if n == 0 {
            return Ok(None);
        }
        let mut r = [0u8; REPORT_LEN];
        let n = n.min(REPORT_LEN);
        r[..n].copy_from_slice(&buf[..n]);
        Ok(Some(r))
    }
}

/// 1 往復の失敗理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// 照合する応答が来なかった (500 ms × 2 回)。値は送ったコマンド id。
    Timeout(u8),
    /// キーボードがそのコマンド/値に対応していない (応答先頭 0xFF)。
    Unhandled(u8),
    /// HID の読み書き自体の失敗 (抜去など)。
    Io(String),
}

impl From<LinkError> for HubError {
    fn from(e: LinkError) -> Self {
        match e {
            LinkError::Timeout(c) => {
                HubError::Protocol(format!("VIA の応答がありません (コマンド {c:#04x})"))
            }
            LinkError::Unhandled(c) => HubError::Protocol(format!(
                "キーボードが VIA コマンド {c:#04x} に対応していません"
            )),
            // 有線の raw HID で読み書きが失敗するのは抜かれたとき — UI に開き直させる。
            LinkError::Io(_) => HubError::Disconnected,
        }
    }
}

pub type LinkResult<T> = Result<T, LinkError>;

/// VIA の通信路。コマンドごとの読み書きをここに集める。
pub struct Link<T: RawHid> {
    hid: T,
}

impl<T: RawHid> Link<T> {
    pub fn new(hid: T) -> Self {
        Self { hid }
    }

    /// `req` (先頭 = コマンド id) を送り、先頭 `echo` バイトが要求と同じ応答を返す。
    pub fn call(&mut self, req: &[u8], echo: usize) -> LinkResult<Report> {
        let mut r = [0u8; REPORT_LEN];
        r[..req.len()].copy_from_slice(req);
        for _ in 0..2 {
            self.drain();
            self.hid.send(&r).map_err(LinkError::Io)?;
            let deadline = Instant::now() + TIMEOUT;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                let wait = left.as_millis().clamp(1, 100) as i32;
                let Some(resp) = self.hid.recv(wait).map_err(LinkError::Io)? else {
                    continue;
                };
                if resp[1..echo] != r[1..echo] {
                    continue;
                }
                if resp[0] == r[0] {
                    return Ok(resp);
                }
                if resp[0] == cmd::UNHANDLED {
                    return Err(LinkError::Unhandled(r[0]));
                }
            }
        }
        Err(LinkError::Timeout(r[0]))
    }

    /// 送る前に溜まっている入力を捨てる (前回タイムアウトした要求の遅れた応答を
    /// 次の要求の応答と取り違えないため)。
    fn drain(&mut self) {
        for _ in 0..64 {
            match self.hid.recv(0) {
                Ok(Some(_)) => continue,
                _ => break,
            }
        }
    }

    pub fn protocol_version(&mut self) -> LinkResult<u16> {
        let r = self.call(&[cmd::GET_PROTOCOL_VERSION], 1)?;
        Ok(u16::from_be_bytes([r[1], r[2]]))
    }

    /// キーボード値 (`kbval::*`) を u32 で。
    pub fn keyboard_value(&mut self, id: u8) -> LinkResult<u32> {
        let r = self.call(&[cmd::GET_KEYBOARD_VALUE, id], 2)?;
        Ok(u32::from_be_bytes([r[2], r[3], r[4], r[5]]))
    }

    pub fn layer_count(&mut self) -> LinkResult<u8> {
        Ok(self.call(&[cmd::GET_LAYER_COUNT], 1)?[1])
    }

    /// 動的キーマップ全体 (層 → 行 → 列の順、1 キー 2 B ビッグエンディアン) の先頭 `len` B。
    pub fn keymap_buffer(&mut self, len: usize) -> LinkResult<Vec<u8>> {
        self.read_buffer(cmd::KEYMAP_GET_BUFFER, len)
    }

    pub fn set_keycode(&mut self, layer: u8, row: u8, col: u8, kc: u16) -> LinkResult<()> {
        let [hi, lo] = kc.to_be_bytes();
        self.call(&[cmd::SET_KEYCODE, layer, row, col, hi, lo], 6)
            .map(|_| ())
    }

    /// カスタム値 (チャネル `ch` の `id`) の先頭 `len` B。
    pub fn custom_value(&mut self, ch: u8, id: u8, len: usize) -> LinkResult<Vec<u8>> {
        let r = self.call(&[cmd::CUSTOM_GET_VALUE, ch, id], 3)?;
        Ok(r[3..3 + len].to_vec())
    }

    /// カスタム値を設定する (RAM のみ。保存は `custom_save`)。
    pub fn set_custom_value(&mut self, ch: u8, id: u8, data: &[u8]) -> LinkResult<()> {
        let mut req = vec![cmd::CUSTOM_SET_VALUE, ch, id];
        req.extend_from_slice(data);
        self.call(&req, req.len()).map(|_| ())
    }

    /// チャネル `ch` のカスタム値を EEPROM に保存する。
    pub fn custom_save(&mut self, ch: u8) -> LinkResult<()> {
        self.call(&[cmd::CUSTOM_SAVE, ch], 2).map(|_| ())
    }

    pub fn macro_count(&mut self) -> LinkResult<u8> {
        Ok(self.call(&[cmd::MACRO_GET_COUNT], 1)?[1])
    }

    pub fn macro_buffer_size(&mut self) -> LinkResult<u16> {
        let r = self.call(&[cmd::MACRO_GET_BUFFER_SIZE], 1)?;
        Ok(u16::from_be_bytes([r[1], r[2]]))
    }

    pub fn macro_buffer(&mut self, len: usize) -> LinkResult<Vec<u8>> {
        self.read_buffer(cmd::MACRO_GET_BUFFER, len)
    }

    /// マクロバッファの `offset` から `data` を書く (28 B ずつ)。
    pub fn set_macro_buffer(&mut self, offset: u16, data: &[u8]) -> LinkResult<()> {
        for (i, chunk) in data.chunks(CHUNK).enumerate() {
            let [hi, lo] = (offset + (i * CHUNK) as u16).to_be_bytes();
            let mut req = vec![cmd::MACRO_SET_BUFFER, hi, lo, chunk.len() as u8];
            req.extend_from_slice(chunk);
            self.call(&req, req.len())?;
        }
        Ok(())
    }

    /// get buffer 系 (`[cmd, offset_hi, offset_lo, size]` → 応答 4 B 目から) を 28 B ずつ。
    fn read_buffer(&mut self, command: u8, len: usize) -> LinkResult<Vec<u8>> {
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            let n = (len - out.len()).min(CHUNK);
            let [hi, lo] = (out.len() as u16).to_be_bytes();
            let r = self.call(&[command, hi, lo, n as u8], 4)?;
            out.extend_from_slice(&r[4..4 + n]);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::via::fake::FakeVia;

    fn report(b: &[u8]) -> Report {
        let mut r = [0u8; REPORT_LEN];
        r[..b.len()].copy_from_slice(b);
        r
    }

    #[test]
    fn reads_the_board_values() {
        let (fake, kb) = FakeVia::air60();
        let mut link = Link::new(fake);
        assert_eq!(link.protocol_version().unwrap(), 12);
        assert_eq!(link.layer_count().unwrap(), 8);
        assert_eq!(link.macro_count().unwrap(), 16);
        assert_eq!(link.macro_buffer_size().unwrap(), 512);
        // 12 はキーコード版を持たない (未対応の値 = 先頭 0xFF)。
        assert_eq!(
            link.keyboard_value(kbval::KEYCODES_VERSION),
            Err(LinkError::Unhandled(cmd::GET_KEYBOARD_VALUE))
        );
        // 要求フレーム: 32 B、先頭がコマンド id、残りは 0。
        let log = kb.lock().unwrap().log.clone();
        assert_eq!(log[0], report(&[0x01]));
        assert_eq!(log[1], report(&[0x11]));
    }

    #[test]
    fn keymap_buffer_is_read_in_28_byte_chunks() {
        let (fake, kb) = FakeVia::air60();
        let mut link = Link::new(fake);
        let len = 8 * 6 * 17 * 2;
        let bytes = link.keymap_buffer(len).unwrap();
        let want: Vec<u8> = kb
            .lock()
            .unwrap()
            .keymap
            .iter()
            .flat_map(|k| k.to_be_bytes())
            .collect();
        assert_eq!(bytes, want);
        let log = kb.lock().unwrap().log.clone();
        assert_eq!(log.len(), len.div_ceil(CHUNK));
        // 2 回目は offset 28 から 28 B、最後は余りだけ。
        assert_eq!(&log[1][..4], &[0x12, 0x00, 0x1C, 0x1C]);
        let last = log.last().unwrap();
        assert_eq!(last[3] as usize, len % CHUNK);
    }

    #[test]
    fn replies_for_other_requests_are_skipped() {
        let (fake, kb) = FakeVia::air60();
        let mut link = Link::new(fake);
        // 別アプリの要求への応答 (offset 違い) が先に届いても、自分の応答を待つ。
        kb.lock().unwrap().stray = vec![report(&[0x12, 0x01, 0x00, 0x1C, 0xAA])];
        let r = link.keymap_buffer(4).unwrap();
        let k = kb.lock().unwrap().keymap[0].to_be_bytes();
        assert_eq!(&r[..2], &k);
    }

    #[test]
    fn a_lost_reply_is_sent_again_once() {
        let (fake, kb) = FakeVia::air60();
        let mut link = Link::new(fake);
        kb.lock().unwrap().drop_replies = 1;
        assert_eq!(link.layer_count().unwrap(), 8);
        assert_eq!(kb.lock().unwrap().log.len(), 2);
        kb.lock().unwrap().drop_replies = 2;
        assert_eq!(
            link.layer_count(),
            Err(LinkError::Timeout(cmd::GET_LAYER_COUNT))
        );
    }
}
