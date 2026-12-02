# system_profiler の Bluetooth 出力 (手で作った見本)

`system_profiler SPBluetoothDataType -json -detailLevel mini` の形だけを写したもの。
実機の出力そのものではない (他の機器名・アドレス・シリアルを含めないため)。

- `device_connected`: 架空のヘッドセット (電池の行なし) と NuPhy Air60 V2。NuPhy の機器名は実機と同じく
  `"NuPhy Air60 V2 Bluetooth"` + 空白 + U+3000 (全角空白, UTF-8 のまま) + 空白。電池は `"100%"`。
- `device_not_connected`: 架空のマウス (電池の行あり)。接続していないので読まない。
- 実機では接続中でも `device_batteryLevelMain` が無いことがある (テストでは行を消して再現する)。
