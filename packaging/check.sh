#!/bin/sh
# Confere se um Requester instalado inicia: ele responde como servidor MCP, sem tela.
set -eu
REQUESTER_DATA_DIR=$(mktemp -d)
export REQUESTER_DATA_DIR
out=$(printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"create_request","arguments":{"name":"Check","url":"https://example.com"}}}' |
    "$1" mcp)
echo "$out"
echo "$out" | grep -q '"serverInfo"'
echo "$out" | grep -q '"isError":false'
grep -q '"Check"' "$REQUESTER_DATA_DIR/workspace.json"
