# NuPhy Air60 V2 (VIA) — 合成フィクスチャ

**ここのフレームは実機の記録ではありません (synthetic)。** テスト用の偽キーボード
(`crates/devhub-hid/src/via/fake.rs`) に `via::link::Link` から要求を送り、その要求と応答を
保存したものです。偽キーボードは QMK の VIA 応答規則 (要求をそのまま返して値だけ書き換える・
未対応は先頭 0xFF) を docs から写したもので、Air60 V2 純正ファーム相当の値
(プロトコル 12・8 層・6×17・RGB Matrix・マクロ 16 本 / 512 B) を持たせています。

- 照合テスト: `crates/devhub-hid/src/via/fixture_tests.rs`
  (要所のバイトは docs/PROTOCOL_NOTES.md §8.2 の表と手で突き合わせる)
- 作り直し: `DEVHUB_WRITE_FIXTURES=1 cargo test -p devhub-hid via::fixture_tests`
- 実機で記録したら `hw_<name>.req.bin` / `hw_<name>.resp.bin` として並べ、形が同じかを確かめる。

すべて 32 B (raw HID の report ID は含まない。hidapi へは先頭に 0 を足した 33 B で書く)。

| 名前 | 要求 | 応答で読むところ |
|---|---|---|
| `protocol_version` | `01` | `[1..3]` = 版 (BE) → `00 0C` = 12 |
| `firmware_version` | `02 04` | `[2..6]` = `VIA_FIRMWARE_VERSION` (BE) |
| `keycodes_version_unhandled` | `02 06` | 先頭 `FF` = 未対応 (プロトコル 12 には無い値) |
| `layer_count` | `11` | `[1]` = 層数 → 8 |
| `keymap_chunk0` | `12 00 00 1C` | `[4..32]` = 層 0 の先頭 14 キー (BE) |
| `rgb_get_effect` | `08 03 02` | `[3]` = エフェクト (0 = 消灯) |
| `rgb_get_color` | `08 03 04` | `[3]` = 色相、`[4]` = 彩度 |
| `rgb_set_effect_30` | `07 03 02 1E` | 要求のまま (RAM に反映のみ) |
| `rgb_save` | `09 03` | 要求のまま (EEPROM に保存) |
| `set_keycode_l7_esc_f13` | `05 07 00 00 00 68` | 要求のまま (層 7 の Esc = F13) |
| `macro_count` | `0C` | `[1]` = スロット数 → 16 |
| `macro_buffer_size` | `0D` | `[1..3]` = バッファ長 (BE) → 512 |
| `macro_chunk0` | `0E 00 00 1C` | `[4..32]` = バッファ先頭 (`"hi" 00` …) |
| `macro_guard_ff` | `0F 01 FF 01 FF` | 要求のまま (書き込み中の印: 最終バイト 0xFF) |
