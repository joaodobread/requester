//! Pergunta ao GitHub se há versão nova. Só avisa: quem instala é a pessoa.

use crate::engine::chain;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const EVERY: Duration = Duration::from_secs(24 * 3600);
const LATEST: &str = "https://api.github.com/repos/joaodobread/requester/releases/latest";

/// `1.2.3`, com ou sem `v`. Uma versão de teste (`1.2.3-beta`) não conta.
fn parse(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.trim().trim_start_matches('v').split('.');
    let mut next = || parts.next()?.parse().ok();
    let found = [next()?, next()?, next()?];
    parts.next().is_none().then_some(found)
}

pub fn newer(version: &str, than: &str) -> bool {
    matches!((parse(version), parse(than)), (Some(a), Some(b)) if a > b)
}

/// A página é montada aqui, e não lida da resposta.
pub fn page(version: &str) -> String {
    format!("https://github.com/joaodobread/requester/releases/tag/v{version}")
}

/// A versão publicada, se ela já tem o arquivo deste sistema: o do Mac costuma chegar depois.
fn read(release: &Value) -> Option<String> {
    let file = if cfg!(windows) {
        ".exe"
    } else if cfg!(target_os = "macos") {
        ".dmg"
    } else {
        ".deb"
    };
    let [a, b, c] = parse(release["tag_name"].as_str()?)?;
    let ready = release["assets"].as_array()?.iter().any(|x| x["name"].as_str().is_some_and(|n| n.ends_with(file)));
    ready.then(|| format!("{a}.{b}.{c}"))
}

/// Uma conexão própria: sem os cookies das requests, e sempre conferindo o certificado.
pub async fn latest(proxy: String) -> Result<Option<String>, String> {
    let mut client = reqwest::Client::builder().user_agent(concat!("Requester/", env!("CARGO_PKG_VERSION"))).timeout(Duration::from_secs(20));
    if !proxy.trim().is_empty() {
        client = client.proxy(reqwest::Proxy::all(proxy.trim()).map_err(|e| chain(&e))?);
    }
    let ask = async {
        let bytes = client.build()?.get(LATEST).header("Accept", "application/vnd.github+json").send().await?.error_for_status()?.bytes().await?;
        Ok::<_, reqwest::Error>(bytes)
    };
    let bytes = ask.await.map_err(|e| chain(&e))?;
    Ok(read(&serde_json::from_slice(&bytes).map_err(|e| e.to_string())?))
}

/// Comando que atualiza esta instalação, quando há um.
pub fn command() -> Option<&'static str> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let program = std::env::current_exe().ok()?;
    let local = std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/bin"));
    if local.is_some_and(|l| program.starts_with(l)) && Path::new("/usr/bin/dpkg").exists() {
        return Some("curl -fsSL https://raw.githubusercontent.com/joaodobread/requester/main/packaging/install-user.sh | sh");
    }
    let apt = program.starts_with("/usr/bin") && Path::new("/etc/apt/sources.list.d/requester.list").exists();
    apt.then_some("sudo apt update && sudo apt install --only-upgrade requester")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_versions() {
        assert!(newer("0.10.0", "0.9.9") && newer("v1.0.0", "0.99.99"));
        assert!(!newer("0.2.0", "0.2.0") && !newer("0.1.9", "0.2.0"));
        assert!(!newer("1.0.0-beta", "0.1.0") && !newer("lixo", "0.1.0") && !newer("1.0", "0.1.0"));
    }

    #[test]
    fn waits_for_the_file_of_this_system() {
        let all = json!({"tag_name": "v1.2.3", "assets": [{"name": "a.deb"}, {"name": "a.dmg"}, {"name": "a.exe"}]});
        assert_eq!(read(&all).as_deref(), Some("1.2.3"));
        assert_eq!(read(&json!({"tag_name": "v1.2.3", "assets": [{"name": "a.txt"}]})), None);
        assert_eq!(read(&json!({"message": "rate limit"})), None);
    }

    /// Usa a internet: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn asks_github() {
        let found = tokio::runtime::Runtime::new().unwrap().block_on(latest(String::new())).unwrap();
        assert!(found.is_some_and(|v| parse(&v).is_some()));
    }
}
