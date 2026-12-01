//! QMK VIA ドライバ (`DriverKind::Via`)。
//!
//! - `keycode` … QMK キーコード ↔ `KeyAction` と割り当て候補 (純粋関数)
//! - `macros` … 動的マクロバッファ ↔ `MacroDef` (純粋関数)
//! - `link` … 32 B 生 HID の 1 往復とコマンド (`RawHid` で実機/偽キーボードを差し替える)
//! - `models` … 機種表 (配列・層の役割・照明・独自キー)
#[cfg(test)]
pub mod fake;
pub mod keycode;
pub mod link;
pub mod macros;
pub mod models;
