//! Suítes pelo terminal, pelo MCP e em um arquivo levado a outro lugar.

use requester::checks::{Check, Op};
use requester::interop::{self, Bundle, postman};
use requester::mcp::Server;
use requester::model::*;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::Duration;

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn dir() -> Dir {
    let d = Dir(std::env::temp_dir().join(format!("requester-suites-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&d.0).unwrap();
    d
}

/// `/login` dá um token; `/me` só responde 200 com ele.
fn server() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            s.set_read_timeout(Some(Duration::from_millis(80))).unwrap();
            let (mut all, mut buf) = (vec![], [0; 4096]);
            while let Ok(n @ 1..) = s.read(&mut buf) {
                all.extend(&buf[..n]);
            }
            let text = String::from_utf8_lossy(&all).to_lowercase();
            let (code, body) = match () {
                _ if text.contains(" /login ") => ("200 OK", json!({"token": "SEGREDO-123"})),
                _ if text.contains(" /me ") && text.contains("bearer segredo-123") => ("200 OK", json!({"nome": "ana", "perfil-atual": {"id": 7}})),
                _ => ("401 Unauthorized", json!({"erro": "sem token"})),
            };
            let body = body.to_string();
            let _ = write!(s, "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    url
}

fn sample(url: &str) -> Workspace {
    let request = |name: &str, path: &str, checks: Vec<Check>| Request { name: name.into(), url: format!("{{{{host}}}}{path}"), checks, ..Default::default() };
    let login = Request {
        scripts: Scripts { pre: String::new(), post: "pm.environment.set('token', pm.response.json().token)".into() },
        ..request("Login", "/login", vec![Check::new("status", Op::Equals, "2xx"), Check::new("$.token", Op::Exists, "")])
    };
    let mut me = request("Perfil", "/me", vec![Check::new("$.nome", Op::Equals, "{{quem}}"), Check::new("$['perfil-atual'].id", Op::Greater, "5"), Check::new("$.erro", Op::Missing, ""), Check::new("header.content-type", Op::Contains, "json"), Check::new("time", Op::Less, "5000")]);
    me.auth = Auth { kind: AuthKind::Bearer, token: "{{token}}".into(), ..Default::default() };
    let broken = request("Sem token", "/me", vec![]);
    let folder = Folder { name: "Conta".into(), items: [login, me].map(|r| Node::Request(Box::new(r))).into(), ..Default::default() };
    let suites = vec![
        Suite { name: "Boa".into(), steps: vec![folder.id], ..Default::default() },
        Suite { name: "Ruim".into(), steps: vec![broken.id, folder.id], stop_on_failure: true, ..Default::default() },
    ];
    let env = Environment { name: "Local".into(), variables: vec![KeyValue::new("host", url), KeyValue::new("quem", "ana"), KeyValue::new("token", "")], ..Default::default() };
    let other = Environment { name: "Outro".into(), variables: vec![KeyValue::new("host", "http://127.0.0.1:1")], ..Default::default() };
    Workspace { items: vec![Node::Folder(folder), Node::Request(Box::new(broken))], suites, active_env: Some(env.id), environments: vec![env, other], ..Default::default() }
}

fn requester(dir: &Dir, args: &[&str]) -> (i32, String) {
    let Output { status, stdout, stderr } = Command::new(env!("CARGO_BIN_EXE_requester")).arg("test").args(args).env("REQUESTER_DATA_DIR", &dir.0).output().unwrap();
    (status.code().unwrap(), String::from_utf8_lossy(&stdout).into_owned() + &String::from_utf8_lossy(&stderr))
}

#[test]
fn in_the_terminal() {
    let d = dir();
    let ws = sample(&server());
    std::fs::write(d.0.join("workspace.json"), serde_json::to_vec(&ws).unwrap()).unwrap();
    let (code, out) = requester(&d, &["Boa"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("PASS  Conta/Login  200") && out.contains("2 passed, 0 failed") && !out.contains("SEGREDO"), "{out}");

    let xml = d.0.join("r.xml");
    let (code, out) = requester(&d, &["Ruim", "--junit", xml.to_str().unwrap()]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("0 passed, 1 failed, 2 not run"), "{out}");
    let xml = std::fs::read_to_string(xml).unwrap();
    assert!(xml.contains("tests=\"3\" failures=\"1\" skipped=\"2\"") && xml.contains("<failure message="), "{xml}");

    let (code, out) = requester(&d, &["Boa", "--env", "Outro"]);
    assert_eq!(code, 1, "{out}");
    let after: Workspace = serde_json::from_slice(&std::fs::read(d.0.join("workspace.json")).unwrap()).unwrap();
    assert_eq!(after.active_env, ws.active_env, "o ambiente escolhido na tela não muda");
    for args in [&["Nada"][..], &[], &["Boa", "--env", "Nada"], &["Boa", "--x"], &["--file", "/nada.json"]] {
        assert_eq!(requester(&d, args).0, 2, "{args:?}");
    }
}

#[test]
fn from_an_exported_file() {
    let d = dir();
    let ws = sample("http://errado");
    let mut b = Bundle::new(ws.items.clone(), ws.environments.clone(), vec![]);
    b.suites = ws.suites.clone();
    let file = d.0.join("export.json");
    std::fs::write(&file, serde_json::to_vec(&b).unwrap()).unwrap();
    let host = format!("host={}", server());
    let (code, out) = requester(&d, &["--file", file.to_str().unwrap(), "Boa", "--var", &host]);
    assert_eq!(code, 0, "{out}");
    assert!(!d.0.join("workspace.json").exists(), "os dados da pessoa não são tocados");
    let (code, out) = requester(&d, &["--file", file.to_str().unwrap(), "--var", &host]);
    assert_eq!(code, 1, "sem nome, roda tudo: {out}");
    assert!(out.contains("2 passed, 1 failed"), "{out}");

    // As verificações viram testes do Postman e valem o mesmo.
    let Node::Folder(folder) = &ws.items[0] else { panic!() };
    let exported = postman::export_collection(folder).to_string();
    let Node::Folder(back) = &interop::import(&exported).unwrap().items[0] else { panic!() };
    assert!(matches!(&back.items[1], Node::Request(r) if r.checks.is_empty() && r.scripts.post.matches("pm.test(").count() == 5));
    std::fs::write(&file, exported).unwrap();
    let (code, out) = requester(&d, &["--file", file.to_str().unwrap(), "--var", &host, "--var", "quem=ana"]);
    assert!(out.contains("✔ $.nome is {{quem}}") && out.contains("✔ $['perfil-atual'].id is greater than 5") && out.contains("✔ $.erro does not exist"), "{code} {out}");
    let (_, out) = requester(&d, &["--file", file.to_str().unwrap(), "--var", &host, "--var", "quem=bia"]);
    assert!(out.contains("✖ $.nome is {{quem}}"), "{out}");
}

#[test]
fn through_the_mcp() {
    let d = dir();
    let mut ws = sample(&server());
    ws.suites.clear();
    std::fs::write(d.0.join("workspace.json"), serde_json::to_vec(&ws).unwrap()).unwrap();
    let s = Server::new(d.0.clone());
    let ok = |tool: &str, a: Value| -> Value { serde_json::from_str(&s.call(tool, &a).unwrap_or_else(|e| panic!("{tool}: {e}"))).unwrap() };
    let r = ok("update_request", json!({"request": "Sem token", "checks": [{"target": "status", "op": "equals", "value": 401}]}));
    assert_eq!(r["checks"], json!([{"target": "status", "op": "equals", "value": "401"}]));
    ok("save_suite", json!({"name": "Tudo", "steps": ["Conta", "Sem token"]}));
    assert_eq!(ok("list_suites", json!({}))[0]["steps"], json!(["Conta", "Sem token"]));
    let r = ok("run_tests", json!({"name": "Tudo"}));
    assert_eq!((&r["result"], &r["passed"]), (&json!("passed"), &json!(3)), "{r}");
    assert!(!r.to_string().contains("SEGREDO"));
    assert_eq!(ok("run_tests", json!({"name": "Conta"}))["passed"], 2);
    ok("delete_item", json!({"item": "Tudo"}));
    for (tool, a, text) in [
        ("run_tests", json!({"name": "Tudo"}), "no suite or folder"),
        ("save_suite", json!({"name": "x", "steps": ["Nada"]}), "no saved request"),
        ("update_request", json!({"request": "Login", "checks": [{"target": "corpo", "op": "exists"}]}), "invalid target"),
        ("update_request", json!({"request": "Login", "checks": [{"target": "status", "op": "igual"}]}), "checks.op"),
    ] {
        let e = s.call(tool, &a).unwrap_err();
        assert!(e.contains(text), "{e}");
    }
}
