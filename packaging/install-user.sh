#!/bin/sh
# Instala ou atualiza o Requester só para o usuário atual, sem sudo, com a última versão publicada (Linux x86-64, com dpkg).
set -eu
[ "$(uname -m)" = x86_64 ] || { echo "Only x86-64 is supported." >&2; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
url=$(curl -fsSL https://api.github.com/repos/joaodobread/requester/releases/latest | grep -o 'https://github.com/joaodobread/requester/[^"]*_amd64\.deb' | head -n 1)
curl -fsSL "$url" -o "$tmp/requester.deb"
dpkg -x "$tmp/requester.deb" "$tmp/files"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 "$tmp/files/usr/bin/requester" "$HOME/.local/bin/requester"
install -Dm644 "$tmp/files/usr/share/icons/hicolor/scalable/apps/requester.svg" "$data/icons/hicolor/scalable/apps/requester.svg"
mkdir -p "$data/applications"
sed "s|^Exec=.*|Exec=\"$HOME/.local/bin/requester\"|" "$tmp/files/usr/share/applications/requester.desktop" > "$data/applications/requester.desktop"
echo "Installed: $(basename "$url" _amd64.deb | tr _ ' '). Look for Requester in the applications menu."
