#!/usr/bin/env bash
# macOS 用の配布物を作る: release ビルド → dist/Device HUB.app
#   scripts/package-macos.sh [出力先 (既定: dist)]
# 必要なもの: Xcode Command Line Tools (sips / iconutil / codesign)。
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-"$root/dist"}
app="$out/Device HUB.app"
# resident.rs の AGENT_ID (LaunchAgent のラベル) と同じ。
bundle_id=com.devicehub.DeviceHub
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/crates/device-hub/Cargo.toml" | head -n 1)

cargo build --release --locked -p device-hub --manifest-path "$root/Cargo.toml"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/licenses"
cp "$root/target/release/device-hub" "$app/Contents/MacOS/device-hub"

# アイコン: icon.png (512px) から各サイズを作って .icns にまとめる。
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
iconset="$work/AppIcon.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$root/crates/device-hub/assets/icon.png" \
        --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z $((size * 2)) $((size * 2)) "$root/crates/device-hub/assets/icon.png" \
        --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"

cat >"$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key>
	<string>Device HUB</string>
	<key>CFBundleDisplayName</key>
	<string>Device HUB</string>
	<key>CFBundleIdentifier</key>
	<string>$bundle_id</string>
	<key>CFBundleExecutable</key>
	<string>device-hub</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$version</string>
	<key>CFBundleVersion</key>
	<string>$version</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.utilities</string>
	<key>NSHighResolutionCapable</key>
	<true/>
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist" >/dev/null

# ライセンス: Windows 版と同じ一式 + macOS 描画の vendor (gpui-pre-apple / gpui-pre-macos)。
cp "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$root/THIRD_PARTY_NOTICES.md" "$app/Contents/Resources/"
cp "$root"/licenses/* "$app/Contents/Resources/licenses/"
for name in gpui-pre gpui-pre-apple gpui-pre-macos; do
    cp "$root/vendor/$name/LICENSE-APACHE" "$app/Contents/Resources/licenses/$name-LICENSE-APACHE"
done

# ad-hoc 署名: Apple Silicon は署名の無い (または中身と合わない) バンドルを起動しない。
codesign --force --sign - "$app"
codesign --verify --strict "$app"

echo "$app"
