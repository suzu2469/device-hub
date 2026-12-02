//! テスト用の偽 VIA キーボード (メモリ上)。
//!
//! QMK の VIA 応答規則 (要求をそのまま返し値だけ書き換える・未対応は先頭 0xFF) で
//! キーマップ・層数・RGB Matrix の値・マクロバッファを持つ。ドライバの実コードを
//! `RawHid` 越しにこれへつないで、読み書きが「本体の値」に届くことを確かめる。
//! 初期化系・ブートローダー系のコマンドを受けたら panic する (送ってはいけない)。

use super::link::{RawHid, Report, REPORT_LEN};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// RGB Matrix の状態 (QMK の rgb_matrix 設定と同じ持ち方)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub enabled: bool,
    pub mode: u8,
    /// 本体内部の明度 (0..=max)。VIA には 0–255 に引き伸ばして見せる。
    pub val: u8,
    /// `RGB_MATRIX_MAXIMUM_BRIGHTNESS` (Air60 V2 は 196)。
    pub max: u8,
    pub speed: u8,
    pub hue: u8,
    pub sat: u8,
}

/// 偽キーボードの中身。テストはこれを直接見て「本体に届いたか」を確かめる。
#[derive(Debug)]
pub struct Board {
    pub protocol: u16,
    /// キーボード値 0x04 (None = 未対応)。
    pub firmware: Option<u32>,
    /// キーボード値 0x06 (None = 未対応)。
    pub keycodes_version: Option<u32>,
    pub layers: u8,
    pub rows: u8,
    pub cols: u8,
    /// `[layer][row][col]` を平らにしたもの。
    pub keymap: Vec<u16>,
    /// None = RGB Matrix なし (チャネル 3 は未対応)。
    pub rgb: Option<Rgb>,
    /// 最後の custom_save 時点の値 (= 電源を切っても残る値)。
    pub saved_rgb: Option<Rgb>,
    pub macro_count: u8,
    pub macros: Vec<u8>,
    /// 受けた要求 (送信順)。
    pub log: Vec<Report>,
    /// 返した応答 (`log` と同じ順。捨てた応答も含む)。
    pub replies: Vec<Report>,
    /// 次の応答の前に返す無関係な応答 (別アプリ宛て)。
    pub stray: Vec<Report>,
    /// この回数だけ応答を捨てる (再送の確認用)。
    pub drop_replies: usize,
}

impl Board {
    pub fn key_index(&self, layer: u8, row: u8, col: u8) -> usize {
        (layer as usize * self.rows as usize + row as usize) * self.cols as usize + col as usize
    }

    pub fn key(&self, layer: u8, row: u8, col: u8) -> u16 {
        self.keymap[self.key_index(layer, row, col)]
    }

    pub fn set_key(&mut self, layer: u8, row: u8, col: u8, kc: u16) {
        let i = self.key_index(layer, row, col);
        self.keymap[i] = kc;
    }

    fn keymap_bytes(&self) -> Vec<u8> {
        self.keymap.iter().flat_map(|k| k.to_be_bytes()).collect()
    }

    /// 1 要求を処理して応答を返す。
    fn handle(&mut self, req: &Report) -> Report {
        let mut r = *req;
        let be16 = |hi: u8, lo: u8| u16::from_be_bytes([hi, lo]) as usize;
        match req[0] {
            0x01 => r[1..3].copy_from_slice(&self.protocol.to_be_bytes()),
            0x02 => {
                let v = match req[1] {
                    0x04 => self.firmware,
                    0x06 => self.keycodes_version,
                    _ => None,
                };
                match v {
                    Some(v) => r[2..6].copy_from_slice(&v.to_be_bytes()),
                    None => r[0] = 0xFF,
                }
            }
            0x04 => {
                let kc = self.key(req[1], req[2], req[3]);
                r[4..6].copy_from_slice(&kc.to_be_bytes());
            }
            0x05 => self.set_key(req[1], req[2], req[3], be16(req[4], req[5]) as u16),
            0x07..=0x09 => self.custom(req, &mut r),
            0x0C => r[1] = self.macro_count,
            0x0D => r[1..3].copy_from_slice(&(self.macros.len() as u16).to_be_bytes()),
            0x0E => {
                let (off, n) = (be16(req[1], req[2]), req[3] as usize);
                r[4..4 + n].copy_from_slice(&self.macros[off..off + n]);
            }
            0x0F => {
                let (off, n) = (be16(req[1], req[2]), req[3] as usize);
                self.macros[off..off + n].copy_from_slice(&req[4..4 + n]);
            }
            0x11 => r[1] = self.layers,
            0x12 => {
                let (off, n) = (be16(req[1], req[2]), req[3] as usize);
                r[4..4 + n].copy_from_slice(&self.keymap_bytes()[off..off + n]);
            }
            c @ (0x06 | 0x0A | 0x0B | 0x10 | 0x13) => {
                panic!("送ってはいけない VIA コマンド {c:#04x}")
            }
            _ => r[0] = 0xFF,
        }
        r
    }

    /// カスタム値 (チャネル 3 = RGB Matrix だけ持つ)。
    fn custom(&mut self, req: &Report, r: &mut Report) {
        let Some(rgb) = self.rgb.as_mut().filter(|_| req[1] == 3) else {
            r[0] = 0xFF;
            return;
        };
        match (req[0], req[2]) {
            // 明度: VIA の 0–255 ↔ 本体の 0..=max (QMK と同じ縮め方・引き伸ばし方)。
            (0x08, 1) => r[3] = (rgb.val as u16 * 255 / rgb.max as u16) as u8,
            (0x07, 1) => rgb.val = ((req[3] as u16 * (rgb.max as u16 + 1)) >> 8) as u8,
            (0x08, 2) => r[3] = if rgb.enabled { rgb.mode } else { 0 },
            (0x07, 2) => {
                rgb.enabled = req[3] != 0;
                if req[3] != 0 {
                    rgb.mode = req[3];
                }
            }
            (0x08, 3) => r[3] = rgb.speed,
            (0x07, 3) => rgb.speed = req[3],
            (0x08, 4) => r[3..5].copy_from_slice(&[rgb.hue, rgb.sat]),
            (0x07, 4) => (rgb.hue, rgb.sat) = (req[3], req[4]),
            (0x09, _) => self.saved_rgb = self.rgb,
            _ => r[0] = 0xFF,
        }
    }
}

/// `RawHid` として振る舞う偽キーボード。中身は `Arc` で共有してテストから覗く。
pub struct FakeVia {
    board: Arc<Mutex<Board>>,
    out: VecDeque<Report>,
}

impl FakeVia {
    pub fn new(board: Board) -> (Self, Arc<Mutex<Board>>) {
        let board = Arc::new(Mutex::new(board));
        (
            Self {
                board: board.clone(),
                out: VecDeque::new(),
            },
            board,
        )
    }

    /// NuPhy Air60 V2 の純正ファーム相当 (プロトコル 12・8 層・6×17・RGB Matrix・
    /// マクロ 16 本)。層 0 は `0x04 + (index % 26)`、他の層は透過。
    pub fn air60() -> (Self, Arc<Mutex<Board>>) {
        let (layers, rows, cols) = (8u8, 6u8, 17u8);
        let per_layer = rows as usize * cols as usize;
        let keymap = (0..layers as usize * per_layer)
            .map(|i| {
                if i < per_layer {
                    0x04 + (i % 26) as u16
                } else {
                    0x0001
                }
            })
            .collect();
        let rgb = Rgb {
            enabled: true,
            mode: 1,
            val: 150,
            max: 196,
            speed: 127,
            hue: 0,
            sat: 255,
        };
        let mut macros = vec![0u8; 512];
        macros[..3].copy_from_slice(b"hi\0");
        Self::new(Board {
            protocol: 12,
            firmware: Some(0),
            keycodes_version: None,
            layers,
            rows,
            cols,
            keymap,
            rgb: Some(rgb),
            saved_rgb: Some(rgb),
            macro_count: 16,
            macros,
            log: Vec::new(),
            replies: Vec::new(),
            stray: Vec::new(),
            drop_replies: 0,
        })
    }
}

impl RawHid for FakeVia {
    fn send(&mut self, report: &Report) -> Result<(), String> {
        assert_eq!(report.len(), REPORT_LEN);
        let mut b = self.board.lock().unwrap_or_else(|p| p.into_inner());
        b.log.push(*report);
        let reply = b.handle(report);
        b.replies.push(reply);
        self.out.extend(b.stray.drain(..));
        if b.drop_replies > 0 {
            b.drop_replies -= 1;
        } else {
            self.out.push_back(reply);
        }
        Ok(())
    }

    fn recv(&mut self, _timeout_ms: i32) -> Result<Option<Report>, String> {
        Ok(self.out.pop_front())
    }
}
