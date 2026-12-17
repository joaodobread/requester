#!/bin/sh
# Desenvolvimento: recompila a cada mudança no código e reabre o app. Ctrl+C encerra.
set -u
cd "$(dirname "$0")"
app=
stop() { [ -n "$app" ] && kill "$app" 2>/dev/null && wait "$app" 2>/dev/null; app=; }

# O GNOME tira o ícone da janela do atalho do app. Sem um instalado, usa este
# enquanto o script roda, e o remove ao sair para não encobrir uma instalação futura.
data="${XDG_DATA_HOME:-$HOME/.local/share}"
entry="$data/applications/requester.desktop"
if [ -e "$entry" ] || [ -e /usr/share/applications/requester.desktop ]; then
    entry=
else
    mkdir -p "$data/applications"
    sed -e "s|^Exec=.*|Exec=\"$PWD/target/debug/requester\"|" -e "s|^Icon=.*|Icon=$PWD/assets/requester.svg|" \
        packaging/requester.desktop > "$entry"
fi
trap 'stop; [ -z "$entry" ] || rm -f "$entry"; exit 0' INT TERM
state() { find src assets Cargo.toml -type f -exec stat -c '%n %Y %s' {} + 2>/dev/null | sort | cksum; }
last=
while :; do
    now=$(state)
    if [ "$now" != "$last" ]; then
        last=$now
        # Com erro de compilação, a versão anterior continua aberta.
        if cargo build; then
            stop
            ./target/debug/requester &
            app=$!
        fi
    fi
    sleep 0.5
done
