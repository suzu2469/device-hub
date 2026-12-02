# Third-Party Notices

Device HUB bundles or derives from the following third-party works.

## Vendored code

| Package | Copyright | License | Notes |
| --- | --- | --- | --- |
| `vendor/gpui-pre`, `vendor/gpui-pre-windows`, `vendor/gpui-pre-apple`, `vendor/gpui-pre-macos` | Zed Industries | Apache-2.0 (`LICENSE-APACHE` in each source dir; `licenses/gpui-pre*-LICENSE-APACHE` in Windows packages and in `Contents/Resources/licenses/` of the macOS app) | GPUI fork with a GPU backdrop-filter patch; the Apple/macOS crates only carry build fixes. See `vendor/README.md` in the source tree |
| Shader material adapted from gpui-liquid-glass | 1234igor | MIT (`licenses/gpui-liquid-glass-LICENSE-MIT`) | DirectX adaptation of revision `c002c4d3758f934fdfaf173e8214a24eb65a05cd` |

## Bundled fonts (`crates/device-hub/fonts/`)

All embedded into `device-hub.exe` at build time.

| Font | Copyright | License |
| --- | --- | --- |
| Geist | The Geist Project Authors | SIL OFL 1.1 (`licenses/Geist-OFL.txt`) |
| IBM Plex Sans JP | IBM Corp. | SIL OFL 1.1 (`licenses/IBMPlexSansJP-OFL.txt`) |
| Zen Maru Gothic | The Zen Maru Gothic Authors | SIL OFL 1.1 (`licenses/ZenMaruGothic-OFL.txt`) |

## Icons

The UI includes SVG paths derived from [Lucide](https://lucide.dev) (ISC,
with MIT terms for icons derived from Feather). See `licenses/lucide-LICENSE`.

## Analysis material

The repository documents observed protocol behavior and includes device
report captures used as test fixtures. Copies of vendor web bundles and
extracted source files are kept outside the tracked source tree.

| Project | Copyright | License | Use |
| --- | --- | --- | --- |
| [libratbag](https://github.com/libratbag/libratbag) | Red Hat, Inc. and the libratbag contributors | MIT | Protocol reference for the Logitech HID++ 2.0 onboard-profile layout (sector/directory format, button and LED encodings), the Logitech G600 feature-report layout (0xF0 active-state report, 0xF3-0xF5 profile reports, button codes, set-profile/set-resolution commands) and the list of wired HID++ 2.0 mouse PIDs in `registry.rs` (generated from its `data/devices/*.device` files). No code is copied; `crates/devhub-hid/src/hidpp/` and `crates/devhub-hid/src/g600.rs` are independent implementations verified against a G Pro Wireless and a G600 (reads only for the G600). |
| [Solaar](https://github.com/pwr-Solaar/Solaar) | the Solaar contributors | GPL-2.0 | Facts only (no code): the battery voltage-to-percent curve and the LIGHTSPEED receiver product IDs. |
| [QMK Firmware](https://github.com/qmk/qmk_firmware) | the QMK contributors | GPL-2.0-or-later | Facts only (no code): the VIA raw HID command ids and frame layout (`quantum/via.h`), the keycode numbering (`data/constants/keycodes/*.hjson`), the send_string macro encoding, and the rule that the firmware skips macros while the last buffer byte is not zero. `crates/devhub-hid/src/via/` is an independent implementation written from these facts and the QMK and VIA docs. |
| [VIA documentation](https://www.caniusevia.com/docs/specification) | the VIA team | not stated | Protocol reference: custom-value channels and value ids, keyboard values 0x04 and 0x06, the `customKeycodes` to `QK_KB` mapping, and the protocol 12 and 13 lighting keycodes. |
| [NuPhy Air60 V2 VIA definition](https://nuphy.com/pages/json-files-for-nuphy-keyboards) (`nuphy-air60-v2-via.json`) | NuPhy | not stated | Facts only: VID/PID, matrix size, key layout, and the order of the RGB Matrix effects and custom keycodes, re-typed in `crates/devhub-hid/src/via/models.rs`. The JSON file is not in the repository. |
| [nuphy-src/qmk_firmware](https://github.com/nuphy-src/qmk_firmware) | NuPhy and the QMK contributors | GPL-2.0 | Facts only (no code): the Air60 V2 layer count, its `VIA_PROTOCOL_VERSION`, and the roles of the default keymap layers. |
