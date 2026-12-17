//! Conversa com o repositório pelo `git` instalado, com as credenciais que a pessoa já usa.

use super::merge::{self, Merged};
use super::{Choices, Done, Failure, MARKER, Snapshot, SyncConfig, check_marker};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Repo {
    dir: PathBuf,
    url: String,
}

impl From<String> for Failure {
    fn from(e: String) -> Self {
        Failure::Error(e)
    }
}

/// Aceita `dono/repo` como atalho do GitHub.
pub fn normalize(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    let short = url.split('/').count() == 2 && !url.contains([':', '\\', ' ']) && !url.starts_with(['.', '/', '~']);
    if url.is_empty() || url.starts_with('-') || url.contains("::") || url.chars().any(char::is_control) {
        return Err(tr!("Invalid repository address", "Endereço de repositório inválido").into());
    }
    Ok(if short { format!("https://github.com/{url}.git") } else { url.to_owned() })
}

/// `dono/repo` de um endereço do GitHub, em qualquer das formas.
fn github(url: &str) -> Option<&str> {
    ["https://github.com/", "git@github.com:", "ssh://git@github.com/"].iter().find_map(|p| url.strip_prefix(p)).map(|p| p.trim_end_matches(".git"))
}

impl Repo {
    fn command(&self) -> Command {
        let mut c = Command::new("git");
        // Sem isto, cada comando pisca uma janela preta.
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
        // Um app aberto pelo Finder não recebe o PATH do terminal, onde está o `gh`.
        #[cfg(target_os = "macos")]
        c.env("PATH", format!("{}:/opt/homebrew/bin:/usr/local/bin", std::env::var("PATH").unwrap_or_default()));
        for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_NAMESPACE"] {
            c.env_remove(var);
        }
        // Sem terminal não há como responder a uma pergunta: falhar é melhor que travar.
        c.env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C").env("GIT_ALLOW_PROTOCOL", "file:git:http:https:ssh");
        if std::env::var_os("GIT_SSH_COMMAND").is_none() {
            c.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes -o ConnectTimeout=15 -o ServerAliveInterval=10 -o ServerAliveCountMax=3");
        }
        c.arg("-C").arg(&self.dir).args(["-c", "http.lowSpeedLimit=100", "-c", "http.lowSpeedTime=30", "-c", "gc.auto=0"]);
        c
    }

    /// Com o login do `gh`, se ele estiver instalado, além do que o git já conhece.
    fn remote(&self) -> Command {
        let mut c = self.command();
        if self.url.starts_with("https://github.com/") {
            c.args(["-c", "credential.https://github.com.helper=!gh auth git-credential 2>/dev/null"]);
        }
        c
    }

    fn run(&self, mut c: Command, args: &[&str], input: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
        c.args(args).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => tr!("git is not installed on this computer", "O git não está instalado neste computador").to_owned(),
            _ => trf!("Could not run git: {e}", "Não foi possível rodar o git: {e}"),
        })?;
        // Em outra thread: os dois lados podem encher o cano ao mesmo tempo.
        let writer = input.zip(child.stdin.take()).map(|(data, mut stdin)| std::thread::spawn(move || stdin.write_all(&data)));
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if let Some(w) = writer {
            let _ = w.join();
        }
        if out.status.success() { Ok(out.stdout) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()) }
    }

    fn local(&self, args: &[&str]) -> Result<String, String> {
        self.run(self.command(), args, None).map(|o| String::from_utf8_lossy(&o).trim().to_owned())
    }

    fn online(&self, args: &[&str]) -> Result<String, String> {
        self.run(self.remote(), args, None).map(|o| String::from_utf8_lossy(&o).trim().to_owned()).map_err(|e| explain(&e))
    }

    /// Qualquer um lê, mesmo sem login?
    fn is_public(&self) -> bool {
        let Some(name) = github(&self.url) else { return false };
        let url = format!("https://github.com/{name}.git");
        let mut c = self.command();
        c.args(["-c", "credential.helper=", "-c", "http.extraHeader=", "-c", "core.askPass=true"]).env_remove("GIT_ASKPASS").env_remove("SSH_ASKPASS");
        self.run(c, &["ls-remote", "--", &url], None).is_ok()
    }

    /// Branch a usar e se ela já existe.
    fn branch(&self) -> Result<(String, bool), String> {
        let text = self.online(&["ls-remote", "--symref", "--", &self.url, "HEAD", "refs/heads/*"])?;
        let heads: Vec<&str> = text.lines().filter(|l| !l.starts_with("ref:")).filter_map(|l| l.split_once("\trefs/heads/")).map(|(_, b)| b).collect();
        let head = text.lines().find_map(|l| l.strip_prefix("ref: refs/heads/")?.strip_suffix("\tHEAD"));
        let found = head.filter(|h| heads.contains(h)).or(heads.iter().find(|h| **h == "main").copied()).or(heads.first().copied());
        Ok(match found {
            Some(b) => (b.to_owned(), true),
            None => (head.unwrap_or("main").to_owned(), false),
        })
    }

    fn read(&self, commit: &str) -> Result<Snapshot, String> {
        let tree = self.run(self.command(), &["ls-tree", "-r", "-z", "--full-tree", commit], None)?;
        let mut entries = vec![];
        for line in tree.split(|b| *b == 0).filter(|l| !l.is_empty()) {
            let line = String::from_utf8_lossy(line);
            let Some((meta, path)) = line.split_once('\t') else { continue };
            let ours = ["requests/", "folders/", "environments/", "suites/", "protos/"].iter().any(|p| path.starts_with(p)) || !path.contains('/');
            if let ([_, "blob", oid], true) = (&meta.split(' ').collect::<Vec<_>>()[..], ours && path.ends_with(".json")) {
                entries.push((oid.to_string(), path.to_owned()));
            }
        }
        if !entries.iter().any(|(_, p)| p == MARKER) {
            check_marker(&Value::Null)?;
        }
        let input: String = entries.iter().map(|(oid, _)| format!("{oid}\n")).collect();
        let out = self.run(self.command(), &["cat-file", "--batch"], Some(input.into_bytes()))?;
        let mut rest = &out[..];
        let mut files = Snapshot::new();
        for (_, path) in entries {
            // `<oid> blob <tamanho>\n<conteúdo>\n`
            let broken = || trf!("Could not read {path} from the repository", "Não foi possível ler {path} do repositório");
            let end = rest.iter().position(|b| *b == b'\n').ok_or_else(broken)?;
            let size: usize = String::from_utf8_lossy(&rest[..end]).rsplit(' ').next().and_then(|s| s.parse().ok()).ok_or_else(broken)?;
            let mut body = vec![];
            rest = &rest[end + 1..];
            rest.take(size as u64).read_to_end(&mut body).map_err(|e| e.to_string())?;
            rest = rest.get(size + 1..).ok_or_else(broken)?;
            let v = serde_json::from_slice(&body).map_err(|e| trf!("Invalid file in the repository ({path}): {e}", "Arquivo inválido no repositório ({path}): {e}"))?;
            files.insert(path, v);
        }
        check_marker(&files[MARKER])?;
        Ok(files)
    }

    /// Grava só as diferenças, sem mexer em outros arquivos do repositório.
    fn commit(&self, parent: Option<&str>, old: &Snapshot, new: &Snapshot) -> Result<String, String> {
        const REF: &str = "refs/requester/next";
        let changed: Vec<_> = new.iter().filter(|(p, v)| old.get(*p) != Some(*v)).collect();
        let removed: Vec<_> = old.keys().filter(|p| !new.contains_key(*p)).collect();
        let message = message(&changed, &removed, old);
        let now = chrono::Local::now();
        let mut s = format!("commit {REF}\ncommitter Requester <requester@localhost> {} {}\ndata {}\n{message}\n", now.timestamp(), now.format("%z"), message.len()).into_bytes();
        if let Some(p) = parent {
            s.extend(format!("from {p}\n").into_bytes());
        }
        for p in removed {
            s.extend(format!("D {p}\n").into_bytes());
        }
        for (path, v) in changed {
            let mut body = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
            body.push(b'\n');
            s.extend(format!("M 100644 inline {path}\ndata {}\n", body.len()).into_bytes());
            s.extend(body);
            s.push(b'\n');
        }
        s.extend(b"done\n");
        // Sem pai, a referência antiga faria o commit continuar dela.
        let _ = self.local(&["update-ref", "-d", REF]);
        self.run(self.command(), &["fast-import", "--quiet", "--done", "--force"], Some(s))?;
        self.local(&["rev-parse", "--verify", REF])
    }
}

fn message(changed: &[(&String, &Value)], removed: &[&String], old: &Snapshot) -> String {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for (path, _) in changed {
        let verb = if old.contains_key(*path) { "update" } else { "add" };
        if path.contains('/') {
            *count.entry(verb).or_default() += 1;
        }
    }
    let gone = removed.len();
    if gone > 0 {
        count.insert("remove", gone);
    }
    if let ([(path, v)], 0) = (&changed.iter().filter(|(p, _)| p.contains('/')).collect::<Vec<_>>()[..], gone) {
        let verb = if old.contains_key(*path) { "Update" } else { "Add" };
        return format!("{verb} {}", v["name"].as_str().unwrap_or("item").lines().next().unwrap_or_default());
    }
    if count.is_empty() {
        return "Update order and variables".into();
    }
    let text = count.iter().map(|(verb, n)| format!("{verb} {n}")).collect::<Vec<_>>().join(", ");
    format!("Sync: {text}")
}

/// O git fala para quem está no terminal; aqui vai o que fazer.
fn explain(e: &str) -> String {
    let has = |list: &[&str]| list.iter().any(|t| e.contains(t));
    if has(&["could not read Username", "Authentication failed", "Permission denied", "terminal prompts disabled", "Invalid username"]) {
        return tr!("Git could not sign in. In a terminal, run “gh auth login”, or use the repository's SSH address with a key that GitHub knows.", "O git não conseguiu entrar na conta. Em um terminal, rode “gh auth login”, ou use o endereço SSH do repositório com uma chave que o GitHub conheça.").into();
    }
    if has(&["not found", "does not exist", "does not appear to be a git repository"]) {
        return tr!("Repository not found, or your account has no access to it.", "Repositório não encontrado, ou sua conta não tem acesso a ele.").into();
    }
    if has(&["Host key verification failed"]) {
        return tr!("This computer doesn't know the server yet. In a terminal, run “ssh -T git@github.com” once and confirm.", "Este computador ainda não conhece o servidor. Em um terminal, rode “ssh -T git@github.com” uma vez e confirme.").into();
    }
    if has(&["Could not resolve host", "Connection refused", "Connection timed out", "Network is unreachable", "Operation too slow", "unable to access"]) {
        return tr!("No connection to the repository. It will try again later.", "Sem conexão com o repositório. Nova tentativa mais tarde.").into();
    }
    e.lines().last().unwrap_or_default().to_owned()
}

/// Recebe, junta e envia. Não mexe nos dados: quem chama aplica `Done::files` e guarda
/// `Done::commit` como base da próxima vez.
pub fn sync(dir: &Path, config: &SyncConfig, mine: &Snapshot, choices: &Choices) -> Result<Done, Failure> {
    let repo = Repo { dir: dir.to_owned(), url: normalize(&config.url)? };
    if !dir.join("HEAD").exists() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        repo.local(&["init", "--bare", "--quiet", "."])?;
    }
    if config.base.is_none() && !config.allow_public && repo.is_public() {
        return Err(Failure::Public);
    }
    for _ in 0..4 {
        let (branch, exists) = repo.branch()?;
        let (parent, theirs) = if exists {
            repo.online(&["fetch", "--quiet", "--no-tags", "--", &repo.url, &format!("+refs/heads/{branch}:refs/requester/remote")])?;
            let commit = repo.local(&["rev-parse", "--verify", "refs/requester/remote"])?;
            let files = repo.read(&commit)?;
            (Some(commit), files)
        } else {
            (None, Snapshot::new())
        };
        // Um repositório recriado do zero não quer dizer que tudo foi apagado.
        let base = match &config.base {
            Some(b) if exists && repo.local(&["cat-file", "-e", &format!("{b}^{{commit}}")]).is_ok() => repo.read(b)?,
            _ => Snapshot::new(),
        };
        let Merged { files, conflicts } = merge::files(&base, mine, &theirs, choices);
        if !conflicts.is_empty() {
            return Err(Failure::Conflicts(conflicts));
        }
        if let Some(commit) = parent.clone().filter(|_| files == theirs) {
            return Ok(Done { files, commit, pushed: false });
        }
        let commit = repo.commit(parent.as_deref(), &theirs, &files)?;
        match repo.run(repo.remote(), &["push", "--quiet", "--", &repo.url, &format!("{commit}:refs/heads/{branch}")], None) {
            Ok(_) => return Ok(Done { files, commit, pushed: true }),
            // O outro computador enviou no meio do caminho: junta de novo.
            Err(e) if ["[rejected]", "fetch first", "non-fast-forward", "cannot lock ref"].iter().any(|t| e.contains(t)) => {}
            Err(e) => return Err(Failure::Error(explain(&e))),
        }
    }
    Err(Failure::Error(tr!("The repository keeps changing. Try again in a moment.", "O repositório não para de mudar. Tente de novo daqui a pouco.").into()))
}
