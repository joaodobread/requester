#!/bin/sh
# Compila e instala o Requester para o usuário atual (Linux, sem sudo).
set -eu
cd "$(dirname "$0")"
cargo build --release --locked
data="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 target/release/requester "$HOME/.local/bin/requester"
install -Dm644 assets/requester.svg "$data/icons/hicolor/scalable/apps/requester.svg"
mkdir -p "$data/applications"
cat > "$data/applications/requester.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Requester
Comment=HTTP, GraphQL and WebSocket API client
Comment[pt_BR]=Cliente de APIs HTTP, GraphQL e WebSocket
Exec="$HOME/.local/bin/requester"
Icon=requester
Terminal=false
Categories=Development;
StartupWMClass=requester
EOF
echo "Instalado. Procure por Requester no menu de aplicativos."
