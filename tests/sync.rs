//! Dois computadores e um repositório de verdade, em pastas temporárias.

use requester::model::*;
use requester::sync::merge::Side;
use requester::sync::{self, Choices, Failure, SyncConfig, git};
use std::path::PathBuf;
use std::process::Command;

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Pc {
    dir: PathBuf,
    ws: Workspace,
}

impl Pc {
    fn sync(&mut self, choices: &Choices) -> Result<bool, Failure> {
        let config = self.ws.sync.clone().unwrap();
        let done = git::sync(&self.dir, &config, &sync::export(&self.ws), choices)?;
        sync::apply(&mut self.ws, &done.files).unwrap();
        assert_eq!(sync::export(&self.ws), done.files, "o que foi aplicado é o que está no repositório");
        self.ws.sync.as_mut().unwrap().base = Some(done.commit);
        Ok(done.pushed)
    }
    fn ok(&mut self) -> bool {
        self.sync(&Choices::new()).unwrap()
    }
    fn edit(&mut self, id: uuid::Uuid, f: impl FnOnce(&mut Request)) {
        f(self.ws.request_mut(id).unwrap());
    }
    fn names(&self) -> Vec<String> {
        fn go(items: &[Node], out: &mut Vec<String>) {
            for n in items {
                out.push(n.name().to_owned());
                if let Node::Folder(f) = n {
                    out.push("(".into());
                    go(&f.items, out);
                    out.push(")".into());
                }
            }
        }
        let mut out = vec![];
        go(&self.ws.items, &mut out);
        out
    }
}

fn setup() -> (Dir, Pc, Pc, PathBuf) {
    let root = Dir(std::env::temp_dir().join(format!("requester-sync-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&root.0).unwrap();
    let remote = root.0.join("remoto.git");
    // `master` de propósito: o HEAD aponta para uma branch que nunca vai existir.
    assert!(Command::new("git").args(["init", "-q", "--bare", "-b", "master"]).arg(&remote).status().unwrap().success());
    let pc = |name: &str| Pc {
        dir: root.0.join(name),
        ws: Workspace { sync: Some(SyncConfig { url: remote.to_str().unwrap().into(), ..Default::default() }), ..Default::default() },
    };
    let (a, b) = (pc("a"), pc("b"));
    (root, a, b, remote)
}

fn req(name: &str) -> Request {
    Request { name: name.into(), url: format!("https://h/{name}"), ..Default::default() }
}
fn node(r: &Request) -> Node {
    Node::Request(Box::new(r.clone()))
}
fn repo_text(remote: &PathBuf) -> String {
    let out = Command::new("git").arg("-C").arg(remote).args(["log", "-p", "--all"]).output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn everything_arrives_except_secrets() {
    let (_d, mut a, mut b, remote) = setup();
    let mut r = req("login");
    r.url = "https://h/login?api_key=SEGREDO1&x=1".into();
    r.params = vec![KeyValue::new("api_key", "SEGREDO1"), KeyValue::new("x", "1")];
    r.headers = vec![KeyValue::new("Authorization", "Bearer SEGREDO2"), KeyValue::new("Accept", "*/*"), KeyValue::new("X-Token", "{{token}}")];
    r.auth = Auth { kind: AuthKind::Basic, username: "ana".into(), password: "SEGREDO3".into(), ..Default::default() };
    let folder = Folder {
        name: "Api".into(),
        variables: vec![KeyValue::new("senha", "SEGREDO4"), KeyValue::new("host", "h")],
        auth: Auth { kind: AuthKind::Bearer, token: "SEGREDO5".into(), ..Default::default() },
        items: vec![node(&r)],
        ..Default::default()
    };
    let env = Environment {
        name: "Local".into(),
        variables: vec![
            KeyValue::new("token", "SEGREDO6"),
            KeyValue { secret: Some(true), ..KeyValue::new("cpf", "SEGREDO7") },
            KeyValue { secret: Some(false), ..KeyValue::new("publicKey", "aberta") },
        ],
        ..Default::default()
    };
    a.ws.items = vec![Node::Folder(folder)];
    a.ws.environments = vec![env];
    a.ws.globals = vec![KeyValue::new("secret", "SEGREDO8"), KeyValue::new("g", "1")];
    let original = a.ws.items.clone();
    let envs = a.ws.environments.clone();
    assert!(a.ok());
    assert_eq!((&a.ws.items, &a.ws.environments), (&original, &envs), "nada se perde em quem envia");
    let text = repo_text(&remote);
    assert!(!text.contains("SEGREDO"), "{text}");
    assert!(text.contains("aberta") && text.contains("ana"));

    assert!(!b.ok(), "só recebeu");
    let got = b.ws.request(r.id).unwrap();
    assert_eq!((got.headers[0].value.as_str(), got.headers[2].value.as_str(), got.auth.password.as_str()), ("", "{{token}}", ""));
    assert_eq!(b.names(), ["Api", "(", "login", ")"]);
    assert_eq!(b.ws.active_env, Some(envs[0].id));
    assert_eq!(sync::missing_secrets(&b.ws), ["Local: token", "Local: cpf", "Globals: secret", "Api: senha"]);

    // Cada lado preenche o seu, e nenhum apaga o do outro.
    b.ws.environments[0].variables[0].value = "OUTRO1".into();
    b.edit(r.id, |r| {
        r.auth.password = "OUTRO2".into();
        r.description = "nota".into();
    });
    assert!(b.ok());
    assert!(!a.ok());
    assert!(!repo_text(&remote).contains("OUTRO"));
    let mine = a.ws.request(r.id).unwrap();
    assert_eq!((mine.auth.password.as_str(), mine.description.as_str(), mine.url.as_str()), ("SEGREDO3", "nota", r.url.as_str()));
    assert_eq!(a.ws.environments, envs);
    assert_eq!(b.ws.environments[0].variables[0].value, "OUTRO1");
    // Sem mudança, nenhum commit novo.
    assert!(!a.ok() && !b.ok());

    // A URL muda do outro lado: o segredo da query continua aqui.
    b.edit(r.id, |r| {
        r.url = "https://h/v2/login?api_key&x=1".into();
        requester::urlparts::params_from_url(r);
    });
    b.ok();
    a.ok();
    assert_eq!(a.ws.request(r.id).unwrap().url, "https://h/v2/login?api_key=SEGREDO1&x=1");
}

#[test]
fn both_sides_change_the_tree() {
    let (_d, mut a, mut b, _r) = setup();
    let (x, y, z) = (req("x"), req("y"), req("z"));
    let f = Folder { name: "F".into(), items: vec![node(&x), node(&y)], ..Default::default() };
    let g = Folder { name: "G".into(), items: vec![node(&z)], ..Default::default() };
    let (fid, gid) = (f.id, g.id);
    a.ws.items = vec![Node::Folder(f), Node::Folder(g)];
    a.ok();
    b.ok();
    // Campos diferentes da mesma request se juntam.
    a.edit(x.id, |r| r.name = "x2".into());
    b.edit(x.id, |r| r.description = "d".into());
    // Os dois criam na mesma pasta; um move, o outro apaga.
    a.ws.insert(Some(fid), node(&req("novoA")));
    b.ws.insert(Some(fid), node(&req("novoB")));
    a.ws.move_node(y.id, gid, DropPos::Inside);
    b.ws.remove(z.id);
    a.ok();
    b.ok();
    a.ok();
    assert_eq!(a.names(), b.names());
    let r = a.ws.request(x.id).unwrap();
    assert_eq!((r.name.as_str(), r.description.as_str()), ("x2", "d"));
    let mut names = a.names();
    assert_eq!(names.iter().position(|n| n == "G"), Some(names.len() - 4), "{names:?}");
    assert_eq!(names.split_off(names.len() - 2), ["y", ")"]);
    assert!(names.contains(&"novoA".into()) && names.contains(&"novoB".into()) && !names.contains(&"z".into()));

    // Um apaga a pasta; o outro editou algo dentro dela: a edição sobrevive.
    a.ws.remove(fid);
    b.edit(x.id, |r| r.url = "https://h/editada".into());
    a.ok();
    b.ok();
    a.ok();
    assert_eq!(a.names(), b.names());
    assert_eq!(a.ws.request(x.id).unwrap().url, "https://h/editada");
    assert!(!a.names().contains(&"novoA".into()));

    // Cada um coloca uma pasta dentro da outra: ninguém some em um círculo.
    let (p, q) = (Folder { name: "P".into(), ..Default::default() }, Folder { name: "Q".into(), ..Default::default() });
    let (pid, qid) = (p.id, q.id);
    a.ws.items.extend([Node::Folder(p), Node::Folder(q)]);
    a.ok();
    b.ok();
    a.ws.move_node(pid, qid, DropPos::Inside);
    b.ws.move_node(qid, pid, DropPos::Inside);
    a.ok();
    b.ok();
    a.ok();
    assert_eq!(a.names(), b.names());
    assert_eq!(a.names().iter().filter(|n| ["P", "Q"].contains(&n.as_str())).count(), 2);
}

#[test]
fn same_field_is_a_conflict() {
    for side in [Side::Mine, Side::Theirs] {
        let (_d, mut a, mut b, _r) = setup();
        let x = req("x");
        a.ws.items = vec![node(&x)];
        a.ok();
        b.ok();
        a.edit(x.id, |r| r.url = "https://a?p=1".into());
        a.edit(x.id, requester::urlparts::params_from_url);
        b.edit(x.id, |r| r.url = "https://b?q=2".into());
        b.edit(x.id, requester::urlparts::params_from_url);
        // Um rascunho aberto não some nem desfaz o que chegou.
        b.ws.open_tabs = vec![x.id];
        let mut draft = b.ws.request(x.id).unwrap().clone();
        draft.name = "rascunho".into();
        b.ws.edit(draft);
        a.ok();
        let before = b.ws.clone();
        let Err(Failure::Conflicts(c)) = b.sync(&Choices::new()) else { panic!() };
        assert_eq!(b.ws, before);
        assert_eq!((c.len(), c[0].name.as_str(), c[0].fields.len()), (1, "x", 1));
        assert_eq!((c[0].fields[0].mine.as_str(), c[0].fields[0].theirs.as_str()), ("https://b?q=2", "https://a?p=1"));
        b.sync(&Choices::from([(c[0].path.clone(), side)])).unwrap();
        a.ok();
        let (url, param) = if side == Side::Mine { ("https://b?q=2", "q") } else { ("https://a?p=1", "p") };
        for pc in [&a, &b] {
            let r = pc.ws.request(x.id).unwrap();
            assert_eq!((r.url.as_str(), r.params[0].key.as_str(), r.name.as_str()), (url, param, "x"));
        }
        let draft = &b.ws.drafts[&x.id];
        assert_eq!((draft.name.as_str(), draft.url.as_str()), ("rascunho", url));
    }
}

#[test]
fn refuses_foreign_repositories_and_survives_recreated_ones() {
    let (d, mut a, mut b, remote) = setup();
    a.ws.items = vec![node(&req("x"))];
    a.ok();
    // Recriado vazio: volta tudo, em vez de apagar o que está aqui.
    std::fs::remove_dir_all(&remote).unwrap();
    Command::new("git").args(["init", "-q", "--bare"]).arg(&remote).status().unwrap();
    assert!(a.ok());
    assert_eq!(a.names(), ["x"]);
    b.ok();
    assert_eq!(b.names(), ["x"]);

    let work = d.0.join("codigo");
    let git = |args: &[&str]| assert!(Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(&d.0).status().unwrap().success());
    git(&["init", "-q", "-b", "main", work.to_str().unwrap()]);
    std::fs::write(work.join("package.json"), "{}").unwrap();
    git(&["-C", work.to_str().unwrap(), "add", "."]);
    git(&["-C", work.to_str().unwrap(), "commit", "-qm", "x"]);
    b.ws.sync = Some(SyncConfig { url: work.to_str().unwrap().into(), ..Default::default() });
    let Err(Failure::Error(e)) = b.sync(&Choices::new()) else { panic!() };
    assert!(e.contains("other content"), "{e}");
    for bad in ["", "--upload-pack=x", "ext::sh -c x"] {
        assert!(git::normalize(bad).is_err(), "{bad}");
    }
    assert_eq!(git::normalize("ana/apis").unwrap(), "https://github.com/ana/apis.git");
    b.ws.sync = Some(SyncConfig { url: d.0.join("nada").to_str().unwrap().into(), ..Default::default() });
    let Err(Failure::Error(e)) = b.sync(&Choices::new()) else { panic!() };
    assert!(e.contains("not found"), "{e}");
}

/// Muitas requests, com segredos falsos em todo lugar em que o app os protege.
#[test]
fn large_collection_without_leaks() {
    let (_d, mut a, mut b, remote) = setup();
    let items = (0..60).map(|f| {
        let items = (0..25).map(|i| {
            let mut r = req(&format!("r{f}-{i}"));
            r.headers = vec![KeyValue::new("X-Api-Key", format!("SEGREDO{f}{i}")), KeyValue::new("Authorization", "Basic SEGREDO")];
            r.auth = Auth { kind: AuthKind::Bearer, token: format!("SEGREDO-{f}-{i}"), ..Default::default() };
            r.body.form = vec![KeyValue::new("senha", "SEGREDO")];
            r.body.multipart = vec![Part { key: "client_secret".into(), value: "SEGREDO".into(), ..Default::default() }];
            node(&r)
        });
        Node::Folder(Folder { name: format!("f{f}"), items: items.collect(), ..Default::default() })
    });
    a.ws.items = items.collect();
    let before = a.ws.items.clone();
    let t = std::time::Instant::now();
    a.ok();
    assert_eq!(a.ws.items, before);
    b.ok();
    eprintln!("1500 requests, ida e volta: {:?}", t.elapsed());
    assert_eq!(a.names(), b.names());
    assert!(!repo_text(&remote).contains("SEGREDO"));
}

#[test]
fn references_to_responses_are_not_secrets() {
    let (_d, mut a, mut b, _r) = setup();
    let mut r = req("x");
    r.auth = Auth { kind: AuthKind::Bearer, token: "$response(Login, $.token)".into(), ..Default::default() };
    a.ws.items = vec![node(&r)];
    a.ok();
    b.ok();
    assert_eq!(b.ws.request(r.id).unwrap().auth, r.auth);
}

/// Usa a internet: `cargo test -- --ignored`.
#[test]
#[ignore]
fn warns_about_public_repositories() {
    let (d, ..) = setup();
    let config = SyncConfig { url: "octocat/Hello-World".into(), ..Default::default() };
    let r = git::sync(&d.0.join("p"), &config, &sync::export(&Workspace::default()), &Choices::new());
    assert_eq!(r.err(), Some(Failure::Public));
}

#[test]
fn suites_and_checks_travel_too() {
    use requester::checks::{Check, Op};
    let (_d, mut a, mut b, _r) = setup();
    let mut r = req("login");
    r.checks = vec![Check::new("status", Op::Equals, "200")];
    a.ws.items = vec![node(&r)];
    a.ws.suites = vec![Suite { name: "S".into(), steps: vec![r.id], ..Default::default() }];
    a.ok();
    b.ok();
    assert_eq!((&b.ws.suites, &b.ws.request(r.id).unwrap().checks), (&a.ws.suites, &r.checks));
    // Uma verificação nova de cada lado: ficam as duas.
    a.edit(r.id, |r| r.checks.push(Check::new("$.a", Op::Exists, "")));
    b.edit(r.id, |r| r.checks.push(Check::new("$.b", Op::Exists, "")));
    b.ws.suites.push(Suite { name: "T".into(), ..Default::default() });
    a.ok();
    b.ok();
    a.ok();
    assert_eq!(a.ws.request(r.id).unwrap().checks.len(), 3);
    assert_eq!((&a.ws.suites, a.ws.suites.len()), (&b.ws.suites, 2));
    a.ws.suites.clear();
    a.ok();
    b.ok();
    assert!(b.ws.suites.is_empty());
}
