#!/bin/sh
# Monta dist/requester_<versão>_<arch>.deb a partir de target/release/requester.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
bin="${CARGO_TARGET_DIR:-target}/release/requester"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
chmod 755 "$root"

install -Dm755 "$bin" "$root/usr/bin/requester"
install -Dm644 assets/requester.svg "$root/usr/share/icons/hicolor/scalable/apps/requester.svg"
install -Dm644 assets/requester.png "$root/usr/share/icons/hicolor/256x256/apps/requester.png"
install -Dm644 packaging/requester.desktop "$root/usr/share/applications/requester.desktop"
install -Dm644 LICENSE "$root/usr/share/doc/requester/copyright"

# O binário abre as bibliotecas gráficas em tempo de execução, então nenhuma
# ferramenta as descobre sozinha. A versão da libc sai dos símbolos usados.
glibc=$(objdump -T "$bin" | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1 | cut -d_ -f2)
mkdir -p "$root/DEBIAN" dist
cat > "$root/DEBIAN/control" <<EOF
Package: requester
Version: $version
Architecture: $arch
Maintainer: JoaoDoBread <38046340+joaodobread@users.noreply.github.com>
Installed-Size: $(du -ks "$root/usr" | cut -f1)
Depends: libc6 (>= $glibc), libgcc-s1, ca-certificates, libegl1, libgl1, libwayland-client0, libwayland-cursor0, libwayland-egl1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2
Recommends: xdg-desktop-portal, git
Section: devel
Priority: optional
Homepage: https://github.com/joaodobread/requester
Description: Native API client for HTTP, GraphQL, gRPC, SSE and WebSocket
 Folders, environments, value generators, JavaScript pre-request and
 post-response scripts, and import from Postman, Insomnia, OpenAPI and cURL.
 A single native binary, without an account or a cloud service.
EOF
dpkg-deb --build --root-owner-group "$root" "dist/requester_${version}_${arch}.deb"
