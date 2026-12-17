//! Arquivos `.proto`: leitura do disco, com o que eles importam, e compilação.

use super::{ProtoFile, ProtoSet, Schema};
use protox::file::{File, FileResolver, GoogleFileResolver};
use protox::{Compiler, Error};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Uma pasta com mais do que isto não é um projeto, é o disco da pessoa.
const MAX_FILES: usize = 3000;

struct Sources(HashMap<String, String>);

impl FileResolver for Sources {
    fn open_file(&self, name: &str) -> Result<File, Error> {
        match self.0.get(name) {
            Some(text) => File::from_source(name, text),
            None => GoogleFileResolver::new().open_file(name),
        }
    }
}

pub fn compile(files: &[ProtoFile]) -> Result<Schema, String> {
    if files.is_empty() {
        return Err(tr!("There are no .proto files here", "Não há arquivos .proto aqui").into());
    }
    let names: BTreeSet<&str> = files.iter().map(|f| f.name.as_str()).collect();
    let known = |name: &str| names.contains(name) || GoogleFileResolver::new().open_file(name).is_ok();
    let mut missing = BTreeSet::new();
    let sources = files
        .iter()
        .map(|f| {
            let (text, lost) = clean(&f.text, &known);
            missing.extend(lost);
            (f.name.clone(), text)
        })
        .collect();
    let mut compiler = Compiler::with_file_resolver(Sources(sources));
    compiler.include_imports(true).include_source_info(true);
    for f in files {
        compiler.open_file(&f.name).map_err(|e| {
            let place = e.file().filter(|file| !e.to_string().contains(file)).map(|f| format!("{f}: ")).unwrap_or_default();
            let mut text = format!("{place}{e}");
            if !missing.is_empty() {
                let list = missing.iter().cloned().collect::<Vec<_>>().join(", ");
                text.push_str(&trf!("\nMissing imports: {list}. Import the folder that has them.", "\nFaltam estes imports: {list}. Importe a pasta que os contém."));
            }
            text
        })?;
    }
    Ok(Schema::new(compiler.descriptor_pool()))
}

enum Token {
    Word(String),
    Text(String),
    Mark(u8),
}

/// Palavras, textos e sinais com a posição de cada um, sem os comentários.
fn tokens(text: &str) -> Vec<(usize, usize, Token)> {
    let b = text.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let start = i;
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => i = text[i..].find('\n').map_or(b.len(), |n| i + n),
            b'/' if b.get(i + 1) == Some(&b'*') => i = text[i + 2..].find("*/").map_or(b.len(), |n| i + n + 4),
            quote @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != quote {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                let end = i.min(b.len());
                i = (i + 1).min(b.len());
                out.push((start, i, Token::Text(text.get(start + 1..end).unwrap_or_default().to_owned())));
            }
            c if c.is_ascii_alphanumeric() || c == b'_' || c == b'.' => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'.')) {
                    i += 1;
                }
                out.push((start, i, Token::Word(text[start..i].to_owned())));
            }
            c if c.is_ascii_whitespace() || !c.is_ascii() => i += 1,
            c => {
                i += 1;
                out.push((start, i, Token::Mark(c)));
            }
        }
    }
    out
}

/// Tira o que não muda as mensagens e costuma impedir a compilação: as opções de extensões
/// (`option (google.api.http) = …`, `[(validate.rules) = …]`) e os imports que ninguém tem.
/// O texto mantém as linhas no lugar. Devolve também os imports que faltaram.
fn clean(text: &str, known: &dyn Fn(&str) -> bool) -> (String, Vec<String>) {
    let t = tokens(text);
    let mark = |i: usize, c: u8| matches!(t.get(i), Some((_, _, Token::Mark(m))) if *m == c);
    let word = |i: usize, w: &str| matches!(t.get(i), Some((_, _, Token::Word(s))) if s == w);
    // Primeiro item, a partir de `i`, que é um destes sinais fora de qualquer chave.
    let until = |mut i: usize, stop: &[u8]| {
        let mut depth = 0;
        while let Some((_, _, token)) = t.get(i) {
            if let Token::Mark(c) = token {
                match c {
                    c if depth == 0 && stop.contains(c) => break,
                    b'{' | b'[' | b'(' => depth += 1,
                    b'}' | b']' | b')' => depth -= 1,
                    _ => {}
                }
            }
            i += 1;
        }
        i
    };
    let mut cut = vec![];
    let mut missing = vec![];
    let mut i = 0;
    while i < t.len() {
        let start = t[i].0;
        if word(i, "import") && (i == 0 || mark(i - 1, b';')) {
            let end = until(i, b";");
            if let Some(name) = t[i..end].iter().find_map(|(_, _, k)| if let Token::Text(s) = k { Some(s) } else { None })
                && !known(name)
            {
                missing.push(name.clone());
                cut.push((start..t.get(end).map_or(text.len(), |x| x.1), String::new()));
            }
            i = end;
        } else if word(i, "option") && mark(i + 1, b'(') {
            let end = until(i, b";");
            cut.push((start..t.get(end).map_or(text.len(), |x| x.1), String::new()));
            i = end;
        } else if mark(i, b'[') {
            // Só as opções de extensão saem da lista; `deprecated` e `json_name` ficam.
            let close = until(i + 1, b"]");
            let mut at = i + 1;
            let mut keep = vec![];
            let mut extension = false;
            while at < close {
                let end = until(at, b",]").min(close);
                if mark(at, b'(') {
                    extension = true;
                } else if end > at {
                    keep.push(&text[t[at].0..t[end - 1].1]);
                }
                at = end + 1;
            }
            if extension && let Some(last) = t.get(close) {
                let keep = if keep.is_empty() { String::new() } else { format!("[{}]", keep.join(", ")) };
                cut.push((start..last.1, keep));
            }
            i = close;
        }
        i += 1;
    }
    let mut out = text.to_owned();
    for (range, keep) in cut.into_iter().rev() {
        let lines = "\n".repeat(text[range.clone()].matches('\n').count());
        out.replace_range(range, &(keep + &lines));
    }
    (out, missing)
}

/// Os arquivos escolhidos, ou os de uma pasta, e tudo o que eles importam. Devolve
/// também os avisos.
pub fn read(picked: &[PathBuf]) -> Result<(ProtoSet, Option<String>), String> {
    let mut found = vec![];
    let mut name = String::new();
    for path in picked {
        let title = path.file_stem().or(path.file_name()).unwrap_or_default().to_string_lossy().into_owned();
        if path.is_dir() {
            walk(path, path, &mut found)?;
        } else {
            found.push((path.clone(), path.file_name().unwrap_or_default().to_string_lossy().into_owned()));
        }
        if name.is_empty() {
            name = title;
        }
    }
    if found.is_empty() {
        return Err(tr!("There are no .proto files in this folder", "Não há arquivos .proto nesta pasta").into());
    }

    // Caminho no disco → nome com que os outros o importam.
    let mut names: BTreeMap<PathBuf, (String, bool)> = BTreeMap::new();
    let mut texts: HashMap<PathBuf, String> = HashMap::new();
    let mut queue: Vec<PathBuf> = vec![];
    for (path, name) in found {
        queue.push(path.clone());
        names.insert(path, (name, false));
    }
    let mut lost = BTreeSet::new();
    while let Some(path) = queue.pop() {
        let bytes = std::fs::read(&path).map_err(|e| trf!("Could not read {}: {e}", "Não foi possível ler {}: {e}", path.display()))?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        for import in imports(&text) {
            // Um .proto de terceiros não escolhe outros arquivos do computador para ler.
            if !import.ends_with(".proto") || Path::new(&import).components().any(|c| !matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
                lost.insert(import);
                continue;
            }
            let target = path.ancestors().skip(1).map(|dir| dir.join(&import)).find(|p| p.is_file());
            let target = target.or_else(|| names.keys().find(|p| p.ends_with(&import)).cloned());
            match target {
                Some(file) => {
                    if !names.contains_key(&file) {
                        queue.push(file.clone());
                    }
                    names.insert(file, (import, true));
                }
                None if GoogleFileResolver::new().open_file(&import).is_err() => drop(lost.insert(import)),
                None => {}
            }
        }
        texts.insert(path, text);
        if texts.len() > MAX_FILES {
            return Err(too_many());
        }
    }
    let mut files: Vec<ProtoFile> = names
        .into_iter()
        .filter_map(|(path, (name, _))| Some(ProtoFile { name: name.replace('\\', "/"), text: texts.remove(&path)? }))
        .collect();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let set = ProtoSet::new(name, files);
    set.schema()?;
    let warning = (!lost.is_empty()).then(|| {
        let list = lost.into_iter().collect::<Vec<_>>().join(", ");
        trf!("Imported without {list}, which was not found nearby. Nothing used it.", "Importado sem {list}, que não foi encontrado por perto. Nada dependia disso.")
    });
    Ok((set, warning))
}

fn too_many() -> String {
    trf!("This folder has more than {MAX_FILES} .proto files. Choose a smaller one.", "Esta pasta tem mais de {MAX_FILES} arquivos .proto. Escolha uma menor.")
}

fn imports(text: &str) -> Vec<String> {
    let t = tokens(text);
    let is_import = |i: usize| matches!(&t[i].2, Token::Word(w) if w == "import") && (i == 0 || matches!(t[i - 1].2, Token::Mark(b';')));
    (0..t.len())
        .filter(|i| is_import(*i))
        .filter_map(|i| {
            t[i..].iter().take(3).find_map(|(_, _, k)| match k {
                Token::Text(s) => Some(s.clone()),
                _ => None,
            })
        })
        .collect()
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, String)>) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
    for e in entries.flatten() {
        let (path, name) = (e.path(), e.file_name());
        let name = name.to_string_lossy();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() && !name.starts_with('.') && !["node_modules", "target"].contains(&name.as_ref()) {
            walk(root, &path, out)?;
        } else if !kind.is_dir() && path.extension().is_some_and(|x| x == "proto") {
            let relative = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
            out.push((path, relative));
            if out.len() > MAX_FILES {
                return Err(too_many());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const API: &str = r#"syntax = "proto3";
package a;
import "google/api/annotations.proto"; // não vem junto
import "validate/validate.proto";
import "common/money.proto";
service S {
  rpc Get(Req) returns (common.Money) {
    option (google.api.http) = { get: "/v1/{id}" additional_bindings { get: "/x;y" } };
    option deprecated = true;
  }
}
message Req {
  option (validate.disabled) = true;
  string id = 1 [(validate.rules).string = {min_len: 1, in: ["a", "b]"]}, deprecated = true];
  int32 n = 2 [(validate.rules).int32.gt = 0];
  reserved 3, 4;
  string é_comentário = 5; /* fica */
}
"#;

    #[test]
    fn ignores_options_it_does_not_know() {
        let (text, lost) = clean(&API.replace("é_comentário", "x"), &|n| n == "common/money.proto");
        assert_eq!(lost, ["google/api/annotations.proto", "validate/validate.proto"]);
        assert_eq!(text.lines().count(), API.lines().count(), "as linhas continuam no lugar");
        assert!(text.contains("string id = 1 [deprecated = true];"), "{text}");
        assert!(text.contains("int32 n = 2 ;") && text.contains("option deprecated = true;"), "{text}");
        assert!(!text.contains("(validate") && !text.contains("(google"), "{text}");
    }

    #[test]
    fn reads_a_folder_and_what_it_imports() {
        let dir = std::env::temp_dir().join(format!("requester-protos-{}", uuid::Uuid::new_v4()));
        let write = |path: &str, text: &str| {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("proto/api/s.proto", &API.replace("é_comentário", "x"));
        write("proto/common/money.proto", "syntax = \"proto3\"; package common; message Money { int64 cents = 1; }");
        // Um arquivo só: o import é achado subindo as pastas.
        let (set, warning) = read(&[dir.join("proto/api/s.proto")]).unwrap();
        assert_eq!(set.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["common/money.proto", "s.proto"]);
        assert!(warning.unwrap().contains("validate/validate.proto"));
        assert!(set.schema().unwrap().method("a.S/Get").unwrap().deprecated);
        // A pasta de cima: os nomes seguem os imports, e não a pasta escolhida.
        let (set, _) = read(std::slice::from_ref(&dir)).unwrap();
        assert!(set.files.iter().any(|f| f.name == "common/money.proto"));
        // Sem o arquivo que define um tipo usado, o erro diz o que falta.
        std::fs::remove_file(dir.join("proto/common/money.proto")).unwrap();
        let e = read(&[dir.join("proto/api/s.proto")]).unwrap_err();
        assert!(e.contains("common/money.proto") && e.contains("s.proto"), "{e}");
        write("vazia/a.txt", "");
        assert!(read(&[dir.join("vazia")]).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
