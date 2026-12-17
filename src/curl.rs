//! cURL → `Request` e o caminho inverso.

use crate::model::*;
use crate::proto::grpc::Grpc;
use crate::prepare::{Payload, Prepared, has_header};
use crate::urlparts;
use percent_encoding::percent_decode_str;

#[derive(Debug)]
pub struct Parsed {
    pub request: Request,
    pub warnings: Vec<String>,
}

pub fn looks_like_curl(text: &str) -> bool {
    let t = text.trim_start().trim_start_matches("$ ");
    t.strip_prefix("curl").is_some_and(|r| r.starts_with(|c: char| c.is_whitespace() || c == '.'))
}

/// Separa em argumentos como um shell POSIX, incluindo `$'...'`.
fn tokenize(input: &str) -> Result<Vec<String>, String> {
    let mut out = vec![];
    let mut cur: Option<String> = None;
    let mut it = input.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            c if c.is_whitespace() => {
                out.extend(cur.take());
                if c == '\n' && !out.is_empty() {
                    break; // fim do comando; continuações já foram consumidas por `\`
                }
            }
            '\\' => match it.next() {
                Some('\n') => {}
                Some('\r') => {
                    it.next_if_eq(&'\n');
                }
                Some(c) => cur.get_or_insert_default().push(c),
                None => {}
            },
            '\'' => {
                let cur = cur.get_or_insert_default();
                loop {
                    match it.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => return Err(tr!("unclosed single quote", "aspas simples sem fechamento").into()),
                    }
                }
            }
            '"' => {
                let cur = cur.get_or_insert_default();
                loop {
                    match it.next() {
                        Some('"') => break,
                        Some('\\') => match it.next() {
                            Some('\n') => {}
                            Some(c @ ('"' | '\\' | '$' | '`')) => cur.push(c),
                            Some(c) => cur.extend(['\\', c]),
                            None => return Err(tr!("unclosed double quote", "aspas duplas sem fechamento").into()),
                        },
                        Some(c) => cur.push(c),
                        None => return Err(tr!("unclosed double quote", "aspas duplas sem fechamento").into()),
                    }
                }
            }
            '$' if it.peek() == Some(&'\'') => {
                it.next();
                ansi_c(&mut it, cur.get_or_insert_default())?;
            }
            '|' | ';' | '>' | '&' if cur.is_none() => break,
            c => cur.get_or_insert_default().push(c),
        }
    }
    out.extend(cur);
    Ok(out)
}

fn ansi_c(it: &mut std::iter::Peekable<std::str::Chars<'_>>, out: &mut String) -> Result<(), String> {
    // Escapes \x produzem bytes, que só juntos formam UTF-8.
    let mut bytes: Vec<u8> = vec![];
    let push = |bytes: &mut Vec<u8>, c: char| bytes.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
    loop {
        match it.next().ok_or(tr!("unclosed $'...' quote", "aspas $'...' sem fechamento"))? {
            '\'' => break,
            '\\' => {
                let c = it.next().ok_or(tr!("unclosed $'...' quote", "aspas $'...' sem fechamento"))?;
                match c {
                    'n' => bytes.push(b'\n'),
                    't' => bytes.push(b'\t'),
                    'r' => bytes.push(b'\r'),
                    'a' => bytes.push(7),
                    'b' => bytes.push(8),
                    'f' => bytes.push(12),
                    'v' => bytes.push(11),
                    'e' => bytes.push(27),
                    'x' | 'u' | 'U' => {
                        let max = match c {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        let mut code = 0u32;
                        let mut n = 0;
                        while n < max
                            && let Some(d) = it.peek().and_then(|c| c.to_digit(16))
                        {
                            code = code << 4 | d;
                            it.next();
                            n += 1;
                        }
                        if c == 'x' {
                            bytes.push(code as u8);
                        } else {
                            // O Chrome escreve emojis como pares substitutos \uD83D\uDE00.
                            if (0xD800..0xDC00).contains(&code) {
                                let mut ahead = it.clone();
                                if ahead.next() == Some('\\') && ahead.next() == Some('u') {
                                    let low: String = ahead.by_ref().take(4).collect();
                                    if let Ok(low) = u32::from_str_radix(&low, 16)
                                        && (0xDC00..0xE000).contains(&low)
                                    {
                                        code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                        *it = ahead;
                                    }
                                }
                            }
                            push(&mut bytes, char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                    }
                    c => push(&mut bytes, c),
                }
            }
            c => push(&mut bytes, c),
        }
    }
    out.push_str(&String::from_utf8_lossy(&bytes));
    Ok(())
}

/// "Copy as cURL (cmd)" do Windows escapa quase tudo com `^`.
fn uncaret(input: &str) -> String {
    let mut out = String::new();
    let mut it = input.chars().peekable();
    while let Some(c) = it.next() {
        if c != '^' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('\r') => {
                it.next_if_eq(&'\n');
            }
            Some('\n') | None => {}
            Some(c) => out.push(c),
        }
    }
    out
}

/// Opções curtas que consomem um valor.
const SHORT_WITH_ARG: &str = "XHdFuAebTxomwcCDEKPQrtUyYz";
/// Opções longas com valor que não afetam a request.
const LONG_IGNORED_WITH_ARG: &[&str] = &[
    "output", "max-time", "connect-timeout", "write-out", "cookie-jar", "cacert", "capath", "cert", "key", "cert-type",
    "key-type", "pass", "retry", "retry-delay", "retry-max-time", "resolve", "connect-to", "interface", "limit-rate",
    "max-redirs", "ciphers", "tls-max", "proxy-user", "noproxy", "config", "dump-header", "range", "unix-socket",
    "stderr", "trace", "trace-ascii", "proxy", "output-dir", "keepalive-time", "dns-servers", "doh-url", "expect100-timeout",
];

pub fn parse(input: &str) -> Result<Parsed, String> {
    let input = input.trim().trim_start_matches("$ ");
    let text = if input.contains("curl ^\"") || input.contains("^\n") || input.contains("^\r") {
        uncaret(input)
    } else {
        input.to_owned()
    };
    let tokens = tokenize(&text)?;
    let mut args = tokens.into_iter();
    if !args.next().is_some_and(|c| c.eq_ignore_ascii_case("curl") || c.eq_ignore_ascii_case("curl.exe")) {
        return Err(tr!("the command must start with curl", "o comando precisa começar com curl").into());
    }

    let mut req = Request::default();
    let mut warnings: Vec<String> = vec![];
    let mut method: Option<String> = None;
    let mut url: Option<String> = None;
    let mut data: Vec<String> = vec![];
    let mut data_file: Option<String> = None;
    let mut json = false;
    let (mut as_get, mut head) = (false, false);
    let mut upload: Option<String> = None;

    // Normaliza `-XPOST`, `-sSL`, `-H 'x'` e `--opt=valor` para (opção, valor).
    let mut queue: std::collections::VecDeque<String> = args.by_ref().collect();
    let mut only_urls = false;
    while let Some(arg) = queue.pop_front() {
        if only_urls || arg == "-" || !arg.starts_with('-') {
            if url.is_none() {
                url = Some(arg);
            } else {
                warnings.push(trf!("Extra URL ignored: {arg}", "URL extra ignorada: {arg}"));
            }
            continue;
        }
        if arg == "--" {
            only_urls = true;
            continue;
        }
        let (name, inline): (String, Option<String>) = if let Some(long) = arg.strip_prefix("--") {
            match long.split_once('=') {
                Some((n, v)) => (n.to_owned(), Some(v.to_owned())),
                None => (long.to_owned(), None),
            }
        } else {
            let mut chars = arg[1..].chars();
            let c = chars.next().unwrap_or_default();
            let rest = chars.as_str().to_owned();
            if SHORT_WITH_ARG.contains(c) {
                (c.to_string(), (!rest.is_empty()).then_some(rest))
            } else {
                if !rest.is_empty() {
                    queue.push_front(format!("-{rest}"));
                }
                (c.to_string(), None)
            }
        };
        let mut value = || inline.clone().or_else(|| queue.pop_front()).ok_or_else(|| trf!("missing value for {arg}", "falta o valor de {arg}"));
        match name.as_str() {
            "X" | "request" => method = Some(value()?),
            "url" => url = Some(value()?),
            "H" | "header" => {
                let h = value()?;
                if h.starts_with('@') {
                    warnings.push(trf!("Headers from a file are not read: {h}", "Cabeçalhos em arquivo não são lidos: {h}"));
                } else if let Some((k, v)) = h.split_once(':') {
                    // `Nome:` no curl remove o cabeçalho; `Nome;` o envia vazio.
                    if !v.trim().is_empty() {
                        req.headers.push(KeyValue::new(k.trim(), v.trim()));
                    }
                } else if let Some(k) = h.strip_suffix(';') {
                    req.headers.push(KeyValue::new(k.trim(), ""));
                }
            }
            "d" | "data" | "data-ascii" | "data-binary" | "json" => {
                json |= name == "json";
                let v = value()?;
                match v.strip_prefix('@') {
                    Some(path) => data_file = Some(path.to_owned()),
                    None => data.push(v),
                }
            }
            "data-raw" => data.push(value()?),
            "data-urlencode" => {
                let v = value()?;
                match v.split_once('=') {
                    Some(("", content)) => data.push(crate::prepare::encode(content)),
                    Some((k, content)) if !k.contains('@') => {
                        data.push(format!("{k}={}", crate::prepare::encode(content)));
                    }
                    None if !v.contains('@') => data.push(crate::prepare::encode(&v)),
                    _ => warnings.push(trf!("--data-urlencode with a file is not supported: {v}", "--data-urlencode com arquivo não é suportado: {v}")),
                }
            }
            "F" | "form" | "form-string" => {
                let v = value()?;
                let (k, v) = v.split_once('=').ok_or_else(|| trf!("invalid form field: {v}", "campo de formulário inválido: {v}"))?;
                req.body.multipart.push(form_part(k, v, name == "form-string"));
            }
            "u" | "user" => {
                let v = value()?;
                let (u, p) = v.split_once(':').unwrap_or((&v, ""));
                req.auth =
                    Auth { kind: AuthKind::Basic, username: u.into(), password: p.into(), ..Default::default() };
            }
            "oauth2-bearer" => {
                req.auth = Auth { kind: AuthKind::Bearer, token: value()?, ..Default::default() };
            }
            "A" | "user-agent" => req.headers.push(KeyValue::new("User-Agent", value()?)),
            "e" | "referer" => req.headers.push(KeyValue::new("Referer", value()?)),
            "b" | "cookie" => {
                let v = value()?;
                if v.contains('=') {
                    req.headers.push(KeyValue::new("Cookie", v));
                } else {
                    warnings.push(trf!("Cookie file ignored: {v}", "Arquivo de cookies ignorado: {v}"));
                }
            }
            "T" | "upload-file" => upload = Some(value()?),
            "G" | "get" => as_get = true,
            "I" | "head" => head = true,
            "k" | "insecure" => {
                warnings.push(tr!("The command uses -k: to accept invalid certificates, turn off TLS verification in the settings", "O comando usa -k: para aceitar certificados inválidos, desligue a verificação TLS nas configurações").into());
            }
            "digest" | "ntlm" | "negotiate" | "aws-sigv4" => {
                if name == "aws-sigv4" {
                    value()?;
                }
                warnings.push(trf!("--{name} authentication is not supported", "Autenticação --{name} não é suportada"));
            }
            n if n.chars().count() == 1 && SHORT_WITH_ARG.contains(n) => {
                value()?;
            }
            n if LONG_IGNORED_WITH_ARG.contains(&n) => {
                value()?;
            }
            _ => {} // opções sem valor: -s, -L, --compressed...
        }
    }

    req.url = url.ok_or(tr!("no URL found", "nenhuma URL encontrada"))?;
    let has_data = !data.is_empty() || data_file.is_some();
    let joined = data.join(if json { "" } else { "&" });

    if as_get && !data.is_empty() {
        let (base, query, fragment) = urlparts::split(&req.url);
        let query = query.filter(|q| !q.is_empty()).map(|q| format!("{q}&")).unwrap_or_default();
        req.url = format!("{base}?{query}{joined}{fragment}");
    } else if let Some(path) = upload.clone().or(data_file) {
        if !data.is_empty() {
            warnings.push(tr!("The command mixes data and a file; only the file was kept", "O comando mistura dados e arquivo; só o arquivo foi mantido").into());
        }
        if json && header(&req, "content-type").is_none() {
            req.headers.push(KeyValue::new("Content-Type", "application/json"));
        }
        req.body.mode = BodyMode::Binary;
        req.body.file = path;
    } else if !data.is_empty() {
        set_data(&mut req, joined, json);
    } else if !req.body.multipart.is_empty() {
        req.body.mode = BodyMode::Multipart;
    }
    if json && header(&req, "accept").is_none() {
        req.headers.push(KeyValue::new("Accept", "application/json"));
    }

    req.method = method.unwrap_or_else(|| {
        let posts = has_data || req.body.mode == BodyMode::Multipart;
        match () {
            _ if head => "HEAD",
            _ if upload.is_some() => "PUT",
            _ if posts && !as_get => "POST",
            _ => "GET",
        }
        .into()
    });
    if let Some(token) = header(&req, "authorization").and_then(|v| v.strip_prefix("Bearer ")).map(str::to_owned) {
        req.auth = Auth { kind: AuthKind::Bearer, token: token.trim().into(), ..Default::default() };
        req.headers.retain(|h| !h.key.eq_ignore_ascii_case("authorization"));
    }
    if req.auth.kind == AuthKind::Inherit {
        // O comando é completo por si: não deve ganhar credenciais da pasta.
        req.auth.kind = AuthKind::None;
    }
    if req.url.starts_with("ws://") || req.url.starts_with("wss://") {
        req.protocol = Protocol::WebSocket;
    }
    urlparts::params_from_url(&mut req);
    urlparts::sync_path_params(&mut req);
    req.name = suggest_name(&req.url);
    Ok(Parsed { request: req, warnings })
}

fn header<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.headers.iter().find(|h| h.key.eq_ignore_ascii_case(name)).map(|h| h.value.as_str())
}

/// `arquivo=@caminho;type=image/png`
fn form_part(key: &str, value: &str, literal: bool) -> Part {
    let mut part = Part { key: key.into(), ..Default::default() };
    if literal {
        part.value = value.into();
        return part;
    }
    let (main, content_type) = match value.split_once(";type=") {
        Some((m, t)) => (m, t.split(';').next().unwrap_or_default()),
        None => (value, ""),
    };
    part.content_type = content_type.into();
    match main.strip_prefix('@') {
        Some(path) => {
            part.is_file = true;
            part.value = path.split(";filename=").next().unwrap_or_default().trim_matches('"').into();
        }
        None => part.value = main.into(),
    }
    part
}

fn set_data(req: &mut Request, data: String, json: bool) {
    let content_type = header(req, "content-type").map(str::to_owned);
    let mime = content_type.as_deref().unwrap_or_default().split(';').next().unwrap_or_default().trim().to_lowercase();
    let mode = if json || mime == "application/json" || mime.ends_with("+json") {
        BodyMode::Json
    } else if mime.ends_with("/xml") || mime.ends_with("+xml") {
        BodyMode::Xml
    } else if mime.is_empty() || mime == "application/x-www-form-urlencoded" {
        match decode_form(&data) {
            Some(rows) => {
                req.body.form = rows;
                BodyMode::Form
            }
            None => {
                // O curl envia assim mesmo quando o corpo não é um formulário.
                if content_type.is_none() {
                    req.headers.push(KeyValue::new("Content-Type", "application/x-www-form-urlencoded"));
                }
                BodyMode::Text
            }
        }
    } else {
        BodyMode::Text
    };
    req.body.mode = mode;
    if mode != BodyMode::Form {
        req.body.text = data;
    }
    // O tipo padrão do modo já é enviado sozinho; repetir só polui a tabela.
    if content_type.as_deref().map(str::to_lowercase).as_deref() == mode.content_type() {
        req.headers.retain(|h| !h.key.eq_ignore_ascii_case("content-type"));
    }
}

fn decode_form(data: &str) -> Option<Vec<KeyValue>> {
    if data.trim_start().starts_with(['{', '[', '<']) {
        return None;
    }
    let decode = |s: &str| percent_decode_str(&s.replace('+', " ")).decode_utf8().ok().map(|s| s.into_owned());
    data.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=')?;
            Some(KeyValue::new(decode(k)?, decode(v)?))
        })
        .collect()
}

/// Último trecho do caminho, ou o host.
pub fn suggest_name(url: &str) -> String {
    let base = urlparts::split(url).0;
    let path = base.split_once("://").map_or(base, |(_, r)| r).trim_end_matches('/');
    let name = path.rsplit('/').next().unwrap_or_default();
    if name.is_empty() { tr!("New request", "Nova request").into() } else { name.chars().take(60).collect() }
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// O equivalente do curl para gRPC.
fn grpcurl(p: &Prepared, g: &Grpc) -> String {
    let mut parts = vec![];
    if p.url.scheme() == "http" {
        parts.push("-plaintext".to_owned());
    }
    for (k, v) in &p.headers {
        parts.push(format!("-H {}", quote(&format!("{k}: {v}"))));
    }
    if !g.text.trim().is_empty() {
        // Várias mensagens vão uma depois da outra, sem a lista em volta.
        let text = match serde_json::from_str(&g.text) {
            Ok(serde_json::Value::Array(list)) => list.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("\n"),
            _ => g.text.clone(),
        };
        parts.push(format!("-d {}", quote(&text)));
    }
    let port = p.url.port_or_known_default().unwrap_or(80);
    parts.push(format!("{}:{port} {}", p.url.host_str().unwrap_or_default(), g.method));
    format!("grpcurl {}", parts.join(" \\\n  "))
}

pub fn generate(p: &Prepared) -> String {
    if let Payload::Grpc(g) = &p.payload {
        return grpcurl(p, g);
    }
    let mut parts = vec![];
    let has_body = p.payload != Payload::Empty;
    let implied = if has_body { "POST" } else { "GET" };
    match p.method.as_str() {
        "HEAD" if !has_body => parts.push("--head".to_owned()),
        m if m != implied => parts.push(format!("--request {}", quote(m))),
        _ => {}
    }
    parts.push(format!("--url {}", quote(p.url.as_str())));
    for (k, v) in &p.headers {
        parts.push(format!("--header {}", quote(&if v.is_empty() { format!("{k};") } else { format!("{k}: {v}") })));
    }
    match &p.payload {
        Payload::Empty => {}
        Payload::Text(t) => {
            if !has_header(&p.headers, "content-type") {
                parts.push("--header 'Content-Type:'".into());
            }
            parts.push(format!("--data-raw {}", quote(t)));
        }
        Payload::Protobuf { .. } => parts.push("--data-binary @-".into()),
        Payload::Grpc(_) => {}
        Payload::File(f) => parts.push(format!("--data-binary {}", quote(&format!("@{f}")))),
        Payload::Multipart(list) => {
            for part in list {
                let kind = if part.content_type.is_empty() { String::new() } else { format!(";type={}", part.content_type) };
                parts.push(if part.is_file {
                    format!("--form {}", quote(&format!("{}=@\"{}\"{kind}", part.key, part.value)))
                } else if kind.is_empty() {
                    format!("--form-string {}", quote(&format!("{}={}", part.key, part.value)))
                } else {
                    format!("--form {}", quote(&format!("{}={}{kind}", part.key, part.value)))
                });
            }
        }
    }
    let command = format!("curl {}", parts.join(" \\\n  "));
    match &p.payload {
        // Bytes soltos não sobrevivem a um copiar e colar.
        Payload::Protobuf { bytes, .. } => {
            let text: String = bytes.iter().map(|b| format!("\\{b:03o}")).collect();
            format!("printf '{text}' | {command}")
        }
        _ => command,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Request {
        parse(s).unwrap().request
    }

    #[test]
    fn json_post() {
        let r = p("curl -sSL -XPOST 'https://h/v1/users?a=1' \\\n  -H 'Content-Type: application/json' \\\n -H \"Authorization: Bearer abc\" --data-raw '{\"n\":\"O'\\''x\"}'");
        assert_eq!((r.method.as_str(), r.url.as_str(), r.name.as_str()), ("POST", "https://h/v1/users?a=1", "users"));
        assert_eq!((r.body.mode, r.body.text.as_str()), (BodyMode::Json, "{\"n\":\"O'x\"}"));
        assert_eq!((r.auth.kind, r.auth.token.as_str()), (AuthKind::Bearer, "abc"));
        assert!(r.headers.is_empty());
        assert_eq!(r.params, [KeyValue::new("a", "1")]);
    }

    #[test]
    fn forms_uploads_and_get() {
        let r = p("curl h -d a=1+2 -d 'b=%C3%A9' -u me:pa:ss");
        assert_eq!(r.method, "POST");
        assert_eq!(r.body.form, [KeyValue::new("a", "1 2"), KeyValue::new("b", "é")]);
        assert_eq!(r.auth.password, "pa:ss");
        let r = p("curl -F 'f=@/tmp/a b.png;type=image/png' -F n=1 h");
        assert!(r.body.multipart[0].is_file && r.body.multipart[0].content_type == "image/png");
        assert_eq!((r.body.multipart[0].value.as_str(), r.method.as_str()), ("/tmp/a b.png", "POST"));
        let r = p("curl -G h/x --data-urlencode 'q=a b&c' -d z=1");
        assert_eq!((r.method.as_str(), r.url.as_str()), ("GET", "h/x?q=a%20b%26c&z=1"));
        let r = p("curl -T f.bin h");
        assert_eq!((r.method.as_str(), r.body.mode), ("PUT", BodyMode::Binary));
        assert_eq!(p("curl -I h").method, "HEAD");
        assert_eq!(p("curl --json '{}' h").body.mode, BodyMode::Json);
    }

    #[test]
    fn quoting_dialects() {
        let r = p(r#"curl 'h' --data-raw $'{\"a\":\"it\'s \u0021 \xc3\xa9 \uD83D\uDE00\\n\"}' -H 'content-type: application/json'"#);
        assert_eq!(r.body.text, "{\"a\":\"it's ! é 😀\\n\"}");
        let r = p("curl ^\"https://h/a?b=1^&c=2^\" ^\n  -H ^\"content-type: application/json^\" ^\n  --data-raw ^\"^{^\\^\"a^\\^\":1^}^\"");
        assert_eq!((r.url.as_str(), r.body.text.as_str()), ("https://h/a?b=1&c=2", "{\"a\":1}"));
        assert!(parse("curl 'abc").is_err() && parse("wget x").is_err() && parse("curl -s").is_err());
        assert!(parse("curl h -X").is_err());
        assert_eq!(p("curl h | jq .").url, "h");
    }

    #[test]
    fn generated_command_parses_back() {
        use crate::{prepare::prepare_with, vars::Scope};
        for cmd in [
            "curl 'https://h/x?q=it%27s' -X PATCH -H 'X-A: it'\\''s' -H 'content-type: application/json' -d '{\"a\": \"b\\n\"}'",
            "curl https://h/ -d a=1 -d 'b=x%20y'",
            "curl https://h/ -F a=1 -F 'f=@/x y.txt;type=text/plain'",
            "curl -I https://h/",
        ] {
            let first = p(cmd);
            let one = prepare_with(&Scope::default(), &first, &first.auth).unwrap();
            let second = p(&generate(&one));
            let two = prepare_with(&Scope::default(), &second, &second.auth).unwrap();
            assert_eq!((&one.method, &one.url, &one.payload), (&two.method, &two.url, &two.payload), "{cmd}");
            let lower = |h: &[(String, String)]| {
                let mut v: Vec<_> = h.iter().map(|(k, v)| (k.to_lowercase(), v.clone())).collect();
                v.sort();
                v
            };
            assert_eq!(lower(&one.headers), lower(&two.headers), "{cmd}");
        }
    }
}
