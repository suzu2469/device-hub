//! QMK VIA ドライバ (`DriverKind::Via`)。
//!
//! - `keycode` … QMK キーコード ↔ `KeyAction` と割り当て候補 (純粋関数)
//! - `macros` … 動的マクロバッファ ↔ `MacroDef` (純粋関数)
pub mod keycode;
pub mod macros;
