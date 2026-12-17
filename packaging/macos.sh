#!/bin/sh
# Monta dist/Requester-<versão>-macos.dmg, para Apple Silicon e Intel. Só roda no macOS.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export MACOSX_DEPLOYMENT_TARGET=11.0
for target in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$target"
    cargo build --release --locked --target "$target"
done

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
app="$root/Requester.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources" dist
lipo -create -output "$app/MacOS/requester" target/*-apple-darwin/release/requester
cp assets/requester.icns LICENSE "$app/Resources/"
cat > "$app/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Requester</string>
    <key>CFBundleIdentifier</key><string>io.github.joaodobread.requester</string>
    <key>CFBundleExecutable</key><string>requester</string>
    <key>CFBundleIconFile</key><string>requester</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
plutil -lint "$app/Info.plist"
# Assinatura sem certificado: o Apple Silicon não abre programas sem nenhuma.
codesign --force --deep --sign - "$root/Requester.app"
codesign --verify --strict "$root/Requester.app"
ln -s /Applications "$root/Applications"
hdiutil create -quiet -volname Requester -srcfolder "$root" -format UDZO -ov "dist/Requester-$version-macos.dmg"
