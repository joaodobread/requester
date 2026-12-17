#!/bin/sh
# Desenvolvimento: recompila a cada mudança no código e reabre o app. Ctrl+C encerra.
set -u
cd "$(dirname "$0")"
app=
stop() { [ -n "$app" ] && kill "$app" 2>/dev/null && wait "$app" 2>/dev/null; app=; }
trap 'stop; exit 0' INT TERM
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
