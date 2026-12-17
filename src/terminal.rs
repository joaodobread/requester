//! `requester test`: roda os testes no terminal ou em uma integração contínua.

use crate::mcp::Server;
use crate::ui::{App, llm};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const USAGE: &str = "Usage: requester test <suite or folder> [options]
       requester test --file <export.json> [suite or folder] [options]

Sends the requests in order and shows what passed.

  --file <path>       Use an exported Requester, Postman, Insomnia or OpenAPI file instead of
                      the saved data. Without a name, every request in it runs
  --env <name>        Environment to use
  --var <name=value>  Set a variable; can be repeated. Only with --file
  --junit <path>      Also write a JUnit report
  --timeout <s>       Time limit for everything (default 300)

Exit code: 0 all passed, 1 something failed, 2 could not run.";

#[derive(Default)]
struct Options {
    name: Option<String>,
    file: Option<PathBuf>,
    env: Option<String>,
    vars: Vec<(String, String)>,
    junit: Option<PathBuf>,
    timeout: Option<u64>,
}

fn options(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut o = Options::default();
    let mut args = args.peekable();
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--file" => o.file = Some(value()?.into()),
            "--env" => o.env = Some(value()?),
            "--junit" => o.junit = Some(value()?.into()),
            "--timeout" => o.timeout = Some(value()?.parse().map_err(|_| "--timeout needs a number")?),
            "--var" => {
                let v = value()?;
                let (k, v) = v.split_once('=').ok_or("--var needs name=value")?;
                o.vars.push((k.trim().to_owned(), v.to_owned()));
            }
            _ if a.starts_with('-') => return Err(format!("Unknown option {a}")),
            _ if o.name.is_some() => return Err(format!("Unexpected {a:?}; names with spaces need quotes")),
            _ => o.name = Some(a),
        }
    }
    if o.name.is_none() && o.file.is_none() {
        return Err("Say which suite or folder to run".into());
    }
    if o.file.is_none() && !o.vars.is_empty() {
        return Err("--var only works with --file".into());
    }
    Ok(o)
}

/// Devolve o código de saída.
pub fn test(dir: &Path, args: impl Iterator<Item = String>) -> i32 {
    #[cfg(all(windows, not(debug_assertions)))]
    attach_console();
    let args: Vec<String> = args.collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return 0;
    }
    let o = match options(args.into_iter()) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return 2;
        }
    };
    let report = run(dir, &o).and_then(|text| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string()));
    match report {
        Ok(report) => {
            print!("{}", text(&report));
            if let Some(path) = &o.junit
                && let Err(e) = std::fs::write(path, junit(&report))
            {
                eprintln!("Could not write {}: {e}", path.display());
                return 2;
            }
            i32::from(report["result"] != "passed" || !report["timed_out"].is_null())
        }
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

/// O programa de janela do Windows não recebe o terminal de quem o chamou.
#[cfg(all(windows, not(debug_assertions)))]
fn attach_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
        fn GetStdHandle(kind: u32) -> *mut std::ffi::c_void;
    }
    // Com a saída redirecionada para um arquivo, ela já existe.
    unsafe {
        if GetStdHandle(-11i32 as u32).is_null() {
            AttachConsole(u32::MAX);
        }
    }
}

fn run(dir: &Path, o: &Options) -> Result<String, String> {
    let mut arguments = json!({"timeout_seconds": o.timeout.unwrap_or(300)});
    if let Some(n) = &o.name {
        arguments["name"] = n.clone().into();
    }
    if let Some(e) = &o.env {
        arguments["environment"] = e.clone().into();
    }
    let Some(file) = &o.file else { return Server::new(dir.to_owned()).call(llm::TERMINAL, &arguments) };

    struct Temporary(PathBuf);
    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let text = std::fs::read_to_string(file).map_err(|e| format!("Could not read {}: {e}", file.display()))?;
    let temporary = Temporary(std::env::temp_dir().join(format!("requester-test-{}", uuid::Uuid::new_v4())));
    let mut app = App::new(&temporary.0).map_err(|e| e.to_string())?;
    crate::interop::import(&text)?.merge_into(&mut app.ws, None);
    if let Some(name) = &o.env {
        app.ws.active_env = app.ws.environments.iter().find(|e| &e.name == name).map(|e| e.id);
    }
    if app.ws.active_env.is_none() && o.env.is_none() {
        // Sem um ambiente, o que os scripts gravam com `pm.environment` se perderia entre os passos.
        let env = crate::model::Environment { name: "Terminal".into(), ..Default::default() };
        app.ws.active_env = Some(env.id);
        app.ws.environments.push(env);
    }
    for (k, v) in &o.vars {
        // O ambiente tem precedência sobre o resto.
        let active = app.ws.active_env;
        let list = match app.ws.environments.iter_mut().find(|e| Some(e.id) == active) {
            Some(e) => &mut e.variables,
            None => &mut app.ws.globals,
        };
        list.retain(|kv| kv.key != *k);
        list.push(crate::model::KeyValue::new(k, v));
    }
    let app = Mutex::new(app);
    llm::call(&app, &egui::Context::default(), llm::TERMINAL, &arguments)
}

fn text(report: &Value) -> String {
    let mut out = String::new();
    let mut line = |s: String| {
        out.push_str(&s);
        out.push('\n');
    };
    let show = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    for s in report["steps"].as_array().into_iter().flatten() {
        let mark = match s["result"].as_str() {
            Some("passed") => "PASS",
            Some("failed") => "FAIL",
            Some("skipped") => "SKIP",
            _ => "----",
        };
        let status = s["status"].as_u64().map(|n| format!("  {n}")).unwrap_or_default();
        let time = s["time_ms"].as_u64().map(|n| format!("  {n} ms")).unwrap_or_default();
        line(format!("{mark}  {}{status}{time}", show(&s["request"])));
        if !s["error"].is_null() {
            line(format!("      {}", show(&s["error"]).replace('\n', "\n      ")));
        }
        for t in s["tests"].as_array().into_iter().flatten() {
            match t["status"].as_str() {
                Some("failed") => line(format!("      ✖ {}: {}", show(&t["name"]), show(&t["error"]))),
                Some("passed") => line(format!("      ✔ {}", show(&t["name"]))),
                _ => line(format!("      - {}", show(&t["name"]))),
            }
        }
    }
    if let Some(t) = report["timed_out"].as_str() {
        line(t.to_owned());
    }
    line(format!("\n{} passed, {} failed, {} not run, {} ms", report["passed"], report["failed"], report["not_run"], report["time_ms"]));
    out
}

fn junit(report: &Value) -> String {
    let escape = |v: &Value| -> String {
        let text = v.as_str().unwrap_or_default();
        text.chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .map(|c| match c {
                '&' => "&amp;".into(),
                '<' => "&lt;".into(),
                '>' => "&gt;".into(),
                '"' => "&quot;".into(),
                '\n' => "&#10;".into(),
                c => c.to_string(),
            })
            .collect()
    };
    let seconds = |v: &Value| v.as_u64().unwrap_or(0) as f64 / 1000.0;
    let steps = report["steps"].as_array().cloned().unwrap_or_default();
    let mut cases = String::new();
    for s in &steps {
        let problems: Vec<String> = (!s["error"].is_null())
            .then(|| escape(&s["error"]))
            .into_iter()
            .chain(s["tests"].as_array().into_iter().flatten().filter(|t| t["status"] == "failed").map(|t| format!("{}: {}", escape(&t["name"]), escape(&t["error"]))))
            .collect();
        let inner = match s["result"].as_str() {
            Some("passed") => String::new(),
            Some("failed") => format!("<failure message=\"{}\"/>", problems.join("&#10;")),
            _ => "<skipped/>".into(),
        };
        cases.push_str(&format!("  <testcase classname=\"{}\" name=\"{}\" time=\"{}\">{inner}</testcase>\n", escape(&report["name"]), escape(&s["request"]), seconds(&s["time_ms"])));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuite name=\"{}\" tests=\"{}\" failures=\"{}\" skipped=\"{}\" time=\"{}\">\n{cases}</testsuite>\n",
        escape(&report["name"]),
        steps.len(),
        report["failed"],
        steps.iter().filter(|s| !matches!(s["result"].as_str(), Some("passed" | "failed"))).count(),
        seconds(&report["time_ms"])
    )
}
