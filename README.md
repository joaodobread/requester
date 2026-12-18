<img src="assets/requester.svg" width="96" alt="">

# Requester

A native desktop API client, written in Rust with [egui](https://github.com/emilk/egui). One binary, no embedded browser, no account and no cloud.

[Português](README.pt-BR.md)

![Requester](docs/screenshot.png)

## Features

- **HTTP, GraphQL, gRPC, SSE and WebSocket**, with JSON, XML, form, multipart, Protobuf and binary bodies.
- **GraphQL explorer**: loads the schema by introspection, builds the query with clicks, and completes and checks it as you type.
- **gRPC**: lists the methods by server reflection or from your `.proto` files, fills in an example message, and handles streaming in both directions. You read and write JSON.
- **Folders and subfolders** with their own variables, auth and scripts, inherited by everything inside.
- **Variables** (`{{name}}`) from environments, folders and globals, and **named parameters** (`/users/:id`).
- **Value generators**: `{{$uuid}}`, `{{$presentDate}}`, `{{$futureDate(7d)}}`, `{{$randomInt(1, 6)}}` and more.
- **JSON filter** in the response: type `$.items[*].id`, `$..id` or `$.items[?(@.price > 10)].name` and see only that. It stays while you send again.
- **Cookies**: see, edit and delete them one by one (Ctrl+P, "cookies", or in the settings).
- **Response preview**: HTML, Markdown, CSV, text and images, right in the window. Nothing in the page runs or is downloaded; one click opens it in your browser for the full look.
- **Values from other responses**, without a script: `$response(Login, $.token)` uses the last response of the request called Login, and sends it first if there is none. Also `$response(Login, header.Location)`, `status`, and a maximum age: `$response(Login, $.token, 15min)`.
- **Scripts** in JavaScript before sending and after the response, with Postman's `pm` API: set variables, call other requests, sign and test.
- **Tests**: say what each response must have (status, time, a header, a JSON field) without code, or use `pm.test`. Group requests in **suites** and run them in the window or in CI.
- **The whole call**: the Preview tab shows the URL, headers and body with the values in place of the variables, before sending. The Sent tab shows what went out.
- **Comments in JSON bodies**: `//` and `/* */` stay in your request and are removed when sending.
- **Documentation** made from your requests and the responses you received, inside the app. Export it as one HTML page or as OpenAPI 3.
- **One search for everything** (Ctrl+P): find a request, run any command, or paste a cURL and send it.
- **Drafts**: edits only change the saved request on Ctrl+S.
- **Imports** Postman v2.x, Insomnia v4/v5, OpenAPI 3.x, Swagger 2.0 (file or URL) and cURL. **Exports** to Postman, Insomnia v4, OpenAPI and cURL.
- Interface in English and Portuguese, light and dark.

![Scripts and tests](docs/scripts.png)

## Install

Every version has its installers in [Releases](https://github.com/joaodobread/requester/releases).

| System | File | |
|---|---|---|
| Debian, Ubuntu | `.deb` | `sudo apt install ./requester_*.deb`, or the apt repository below |
| Arch, Manjaro | `.pkg.tar.zst` | `sudo pacman -U requester-*.pkg.tar.zst` |
| macOS 11+ | `.dmg` | Open it and drag Requester to Applications |
| Windows 10+ | `-setup.exe` | Run it; no administrator needed |

The macOS and Windows files are **not signed** with a paid certificate, so the system warns you the first time. On macOS, open **System Settings → Privacy & Security** and click **Open Anyway**. On Windows, click **More info → Run anyway**.

### apt repository

From the apt repository, so new versions arrive with `apt upgrade`:

```bash
sudo curl -fsSLo /usr/share/keyrings/requester.gpg https://joaodobread.github.io/requester/requester.gpg
echo "deb [arch=amd64 signed-by=/usr/share/keyrings/requester.gpg] https://joaodobread.github.io/requester stable main" | sudo tee /etc/apt/sources.list.d/requester.list
sudo apt update && sudo apt install requester
```

The `.deb` needs Ubuntu 22.04, Debian 12 or newer, on x86-64.

### Linux without sudo

Installs, or updates, only for your user, on Debian, Ubuntu and derivatives:

```bash
curl -fsSL https://raw.githubusercontent.com/joaodobread/requester/main/packaging/install-user.sh | sh
```

### Updates

When there is a new version, an **Update** button appears in the top bar and says how to install it. The app asks GitHub once a day, without sending any of your data; you can turn this off in the settings.

## Build from source

You need Rust 1.91 or newer and a C compiler.

```bash
cargo run --release      # build and run
./install.sh             # build and install to ~/.local, no sudo
./dev.sh                 # for development: rebuilds and reopens on every code change
cargo test
```

## Run tests in CI

`requester test` sends the requests of a suite or folder and exits with 0 if everything passed, 1 if something failed and 2 if it could not run. Export your requests (**Export → Everything, Requester format**) and use the file:

```bash
requester test "Smoke" --file requester.json --env Staging --var token="$TOKEN" --junit report.xml
```

Without `--file`, it uses the data of the app. A request without tests passes when its status is below 400. **The exported file includes saved tokens and passwords**: remove them before committing it, and pass them with `--var`.

## Connect an LLM (MCP)

Requester is also an MCP server, so an LLM can read, create, change and send your requests. For Claude Code:

```bash
claude mcp add --scope user requester -- requester mcp
```

Other clients take the JSON that **Settings → Copy JSON** gives you. It works with the window open, where you see the changes as they happen, or closed.

- **Secrets show up as `[hidden]`**: passwords, tokens, cookies, and variables, headers and response fields whose name looks secret. The LLM can still send requests that use them. You can show the values, or turn the access off, in the settings.
- What it sends is real. Let your LLM client ask before `send_request` and `delete_item`, above all with production environments: a request that uses your token can go to any address.
- It cannot choose files from your computer to upload.

## Sync between computers

**Sync** in the top bar keeps two or more computers equal through a git repository, with no server. Create an empty **private** repository, paste its address (`you/requester-data` or any git URL) and do the same on the other computer. It uses the `git` on your system and the login it already has (`gh auth login` or an SSH key).

- It syncs on its own after you save and every 5 minutes. Drafts, history and settings stay on each computer.
- Changes to different fields are merged. If the same field changed on both sides, you choose the version. Suites and documentation examples sync too.
- **Secrets are not sent**: passwords and tokens in the auth tab, and headers, parameters, form fields and variables whose name looks secret (`token`, `password`, `key`…). Click 🔒 in the variable tables to change that for a variable. JSON bodies, scripts and notes are sent as they are.

## Your data

Everything stays in `workspace.json`, in `~/.local/share/requester` (Linux), `~/Library/Application Support/Requester` (macOS) or `%APPDATA%\Requester` (Windows). **Tokens and passwords are stored unencrypted**, and exported files include them too. `REQUESTER_DATA_DIR` changes the folder.

Scripts cannot read files or run programs, but they can read your variables and use the network. Check the scripts in collections you get from others, or turn scripts off in the settings.

The [Portuguese README](README.pt-BR.md) has the full reference for variables, scripts and shortcuts.

## Releasing

Change `version` in `Cargo.toml`, commit, and push the tag (`git tag v0.1.0 && git push origin v0.1.0`). GitHub Actions tests, builds the installers for each system, creates the release and updates the apt repository. Before the first one, the repository owner runs `./packaging/setup-apt.sh` once to create the signing key.

## License

[MIT](LICENSE)
