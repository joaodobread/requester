<img src="assets/requester.svg" width="96" alt="">

# Requester

A native desktop API client, written in Rust with [egui](https://github.com/emilk/egui). One binary, no embedded browser, no account and no cloud.

[Português](README.pt-BR.md)

![Requester](docs/screenshot.png)

## Features

- **HTTP, GraphQL, SSE and WebSocket**, with JSON, XML, form, multipart and binary bodies.
- **Folders and subfolders** with their own variables, auth and scripts, inherited by everything inside.
- **Variables** (`{{name}}`) from environments, folders and globals, and **named parameters** (`/users/:id`).
- **Value generators**: `{{$uuid}}`, `{{$presentDate}}`, `{{$futureDate(7d)}}`, `{{$randomInt(1, 6)}}` and more.
- **Scripts** in JavaScript before sending and after the response, with Postman's `pm` API: set variables, call other requests, sign and test.
- **Drafts**: edits only change the saved request on Ctrl+S.
- **Imports** Postman v2.x, Insomnia v4/v5, OpenAPI 3.x, Swagger 2.0 (file or URL) and cURL. **Exports** to Postman and cURL.
- Interface in English and Portuguese, light and dark.

![Scripts and tests](docs/scripts.png)

## Install (Debian, Ubuntu and derivatives)

From the apt repository, so new versions arrive with `apt upgrade`:

```bash
sudo curl -fsSLo /usr/share/keyrings/requester.gpg https://joaodobread.github.io/requester/requester.gpg
echo "deb [arch=amd64 signed-by=/usr/share/keyrings/requester.gpg] https://joaodobread.github.io/requester stable main" | sudo tee /etc/apt/sources.list.d/requester.list
sudo apt update && sudo apt install requester
```

Or download the `.deb` from [Releases](https://github.com/joaodobread/requester/releases) and run `sudo apt install ./requester_*.deb`. It needs Ubuntu 22.04, Debian 12 or newer, on x86-64.

## Build from source

You need Rust 1.91 or newer and a C compiler.

```bash
cargo run --release      # build and run
./install.sh             # build and install to ~/.local, no sudo
./dev.sh                 # for development: rebuilds and reopens on every code change
cargo test
```

## Your data

Everything stays in `~/.local/share/requester/workspace.json`, readable only by your user. **Tokens and passwords are stored unencrypted**, and exported files include them too. `REQUESTER_DATA_DIR` changes the folder.

Scripts cannot read files or run programs, but they can read your variables and use the network. Check the scripts in collections you get from others, or turn scripts off in the settings.

The [Portuguese README](README.pt-BR.md) has the full reference for variables, scripts and shortcuts.

## Releasing

Change `version` in `Cargo.toml`, commit, and push the tag (`git tag v0.1.0 && git push origin v0.1.0`). GitHub Actions tests, builds the `.deb`, creates the release and updates the apt repository. Before the first one, the repository owner runs `./packaging/setup-apt.sh` once to create the signing key.
