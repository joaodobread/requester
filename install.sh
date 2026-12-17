#!/bin/sh
# Compila e instala o Requester para o usuário atual (Linux, sem sudo).
set -eu
cd "$(dirname "$0")"
cargo build --release --locked
data="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 target/release/requester "$HOME/.local/bin/requester"
install -Dm644 assets/requester.svg "$data/icons/hicolor/scalable/apps/requester.svg"
mkdir -p "$data/applications"
sed "s|^Exec=.*|Exec=\"$HOME/.local/bin/requester\"|" packaging/requester.desktop > "$data/applications/requester.desktop"
echo "Instalado. Procure por Requester no menu de aplicativos."
