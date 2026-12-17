//! Persistência local: um único JSON, gravado de forma atômica.

use crate::model::Workspace;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub struct Storage {
    path: PathBuf,
    /// `None` quando outra instância já é dona dos dados.
    lock: Option<File>,
}

pub struct Loaded {
    pub workspace: Option<Workspace>,
    pub notice: Option<String>,
}

/// `REQUESTER_DATA_DIR`, ou o diretório de dados padrão do sistema.
pub fn default_dir() -> PathBuf {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = env("REQUESTER_DATA_DIR") {
        return dir;
    }
    let home = || env("HOME").unwrap_or_else(|| ".".into());
    if cfg!(windows) {
        env("APPDATA").unwrap_or_else(home).join("Requester")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Requester")
    } else {
        env("XDG_DATA_HOME").unwrap_or_else(|| home().join(".local/share")).join("requester")
    }
}

impl Storage {
    pub fn open(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("lock"))?;
        let lock = file.try_lock().is_ok().then_some(file);
        Ok(Self { path: dir.join("workspace.json"), lock })
    }

    pub fn writable(&self) -> bool {
        self.lock.is_some()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Um arquivo ilegível é renomeado, nunca sobrescrito.
    pub fn load(&self) -> io::Result<Loaded> {
        let bytes = match fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Loaded { workspace: None, notice: None }),
            Err(e) => return Err(e),
        };
        match serde_json::from_slice(&bytes) {
            Ok(ws) => Ok(Loaded { workspace: Some(ws), notice: None }),
            Err(e) => {
                let aside = self
                    .path
                    .with_file_name(format!("workspace.corrupt-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S")));
                if self.writable() {
                    fs::rename(&self.path, &aside)?;
                }
                Ok(Loaded {
                    workspace: None,
                    notice: Some(trf!("Unreadable data ({e}). The file was kept at {}", "Dados ilegíveis ({e}). O arquivo foi preservado em {}", aside.display())),
                })
            }
        }
    }

    /// Cópia ao lado, antes de uma mudança grande.
    pub fn backup(&self, ws: &Workspace, name: &str) -> io::Result<()> {
        write_private(&self.path.with_file_name(name), &serde_json::to_vec(ws)?)
    }

    pub fn save(&self, ws: &Workspace) -> io::Result<()> {
        if !self.writable() {
            return Ok(());
        }
        write_private(&self.path, &serde_json::to_vec(ws)?)
    }
}

/// Grava em arquivo temporário e renomeia; no Unix só o dono pode ler, pois há credenciais.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        std::env::temp_dir().join(format!("requester-test-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn roundtrip_and_single_writer() {
        let d = dir();
        let s = Storage::open(&d).unwrap();
        assert!(s.load().unwrap().workspace.is_none());
        let ws = Workspace { globals: vec![crate::model::KeyValue::new("a", "1")], ..Default::default() };
        s.save(&ws).unwrap();
        assert_eq!(s.load().unwrap().workspace.unwrap(), ws);
        let second = Storage::open(&d).unwrap();
        assert!(!second.writable());
        second.save(&Workspace::default()).unwrap();
        assert_eq!(s.load().unwrap().workspace.unwrap(), ws);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn corrupt_file_is_preserved() {
        let d = dir();
        let s = Storage::open(&d).unwrap();
        fs::write(s.path(), "{oops").unwrap();
        let loaded = s.load().unwrap();
        assert!(loaded.workspace.is_none() && loaded.notice.is_some());
        assert!(fs::read_dir(&d).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("corrupt")));
        fs::remove_dir_all(d).unwrap();
    }
}
