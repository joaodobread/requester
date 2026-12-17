//! Junção de três lados: a última versão em comum, a daqui e a do repositório.

use super::{ROOT, Snapshot, file, id_list};
use crate::sync::Choices;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashSet};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Mine,
    Theirs,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub mine: String,
    pub theirs: String,
}

/// Um arquivo em que os dois lados mudaram o mesmo campo.
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    pub path: String,
    pub name: String,
    pub fields: Vec<Field>,
}

pub struct Merged {
    pub files: Snapshot,
    /// Só os que não têm escolha em `choices`.
    pub conflicts: Vec<Conflict>,
}

pub fn files(base: &Snapshot, mine: &Snapshot, theirs: &Snapshot, choices: &Choices) -> Merged {
    let mut out = Snapshot::new();
    let mut conflicts = vec![];
    let paths: BTreeSet<&String> = base.keys().chain(mine.keys()).chain(theirs.keys()).collect();
    for path in paths {
        let (b, m, t) = (base.get(path), mine.get(path), theirs.get(path));
        let merged = if m == t || t == b {
            m.cloned()
        } else if m == b {
            t.cloned()
        } else {
            match (m, t) {
                (Some(m), Some(t)) => {
                    let mut fields = vec![];
                    let side = choices.get(path).copied();
                    let v = if path.starts_with("requests/") {
                        request_fields(b.unwrap_or(&Value::Null), m, t, side.unwrap_or(Side::Mine), &mut fields)
                    } else {
                        value(b.unwrap_or(&Value::Null), m, t, side.unwrap_or(Side::Mine), "", &mut fields)
                    };
                    if side.is_none() && !fields.is_empty() {
                        let name = m["name"].as_str().unwrap_or(path).to_owned();
                        conflicts.push(Conflict { path: path.clone(), name, fields });
                    }
                    Some(v)
                }
                // Apagado de um lado e editado do outro: fica o editado, que não dá para refazer.
                (m, t) => m.or(t).cloned(),
            }
        };
        if let Some(v) = merged {
            out.insert(path.clone(), v);
        }
    }
    tidy(&mut out, &[theirs, mine, base]);
    Merged { files: out, conflicts }
}

pub fn request(base: &Value, mine: &Value, theirs: &Value, side: Side) -> Value {
    request_fields(base, mine, theirs, side, &mut vec![])
}

/// A tabela de parâmetros espelha a URL: as duas precisam vir do mesmo lado.
fn request_fields(base: &Value, mine: &Value, theirs: &Value, side: Side, fields: &mut Vec<Field>) -> Value {
    let pack = |v: &Value| {
        let mut v = v.clone();
        if v.is_object() {
            v["url"] = json!([v["url"].take(), v["params"].take()]);
        }
        v
    };
    let mut out = value(&pack(base), &pack(mine), &pack(theirs), side, "", fields);
    let mut url = out["url"].take();
    out["params"] = url[1].take();
    out["url"] = url[0].take();
    for f in fields.iter_mut().filter(|f| f.name == "url") {
        for (text, v) in [(&mut f.mine, mine), (&mut f.theirs, theirs)] {
            *text = show(&v["url"]);
        }
    }
    out
}

fn show(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => serde_json::to_string_pretty(v).unwrap_or_default(),
    }
}

fn value(base: &Value, mine: &Value, theirs: &Value, side: Side, at: &str, fields: &mut Vec<Field>) -> Value {
    if mine == theirs || theirs == base {
        return mine.clone();
    }
    if mine == base {
        return theirs.clone();
    }
    let inner = |k: &str| if at.is_empty() { k.to_owned() } else { format!("{at}.{k}") };
    if let (Value::Object(m), Value::Object(t)) = (mine, theirs) {
        let mut out = Map::new();
        for k in m.keys().chain(t.keys().filter(|k| !m.contains_key(*k))) {
            let get = |o: &Map<String, Value>| o.get(k).cloned().unwrap_or_default();
            let v = value(&base[k.as_str()], &get(m), &get(t), side, &inner(k), fields);
            if !v.is_null() {
                out.insert(k.clone(), v);
            }
        }
        return Value::Object(out);
    }
    let old = if base.is_null() { Some(vec![]) } else { keys(base) };
    if let (Some(m), Some(t), Some(b)) = (keys(mine), keys(theirs), old) {
        let find = |list: &Value, k: &str| list.as_array().and_then(|a| a.iter().find(|v| key(v) == Some(k))).cloned().unwrap_or_default();
        // Apagado aqui e editado lá (ou o contrário): continua existindo.
        let edited = |k: &String| {
            let (b, m, t) = (find(base, k), find(mine, k), find(theirs, k));
            !b.is_null() && (m.is_null() != t.is_null()) && b != if m.is_null() { t } else { m }
        };
        return order(&b, &m, &t, edited)
            .iter()
            .map(|k| match (find(base, k), find(mine, k), find(theirs, k)) {
                (_, Value::Null, t) => t,
                (_, m, Value::Null) => m,
                (b, m, t) => value(&b, &m, &t, side, &inner(k), fields),
            })
            .collect();
    }
    fields.push(Field { name: at.to_owned(), mine: show(mine), theirs: show(theirs) });
    if side == Side::Mine { mine.clone() } else { theirs.clone() }
}

fn key(v: &Value) -> Option<&str> {
    v.as_str().or_else(|| v["key"].as_str())
}

/// Identificadores de uma lista em que cada item tem o seu: ids, ou linhas com `key`.
fn keys(v: &Value) -> Option<Vec<String>> {
    let list: Vec<String> = v.as_array()?.iter().map(|v| key(v).filter(|k| !k.is_empty()).map(String::from)).collect::<Option<_>>()?;
    let unique: HashSet<&String> = list.iter().collect();
    (unique.len() == list.len()).then_some(list)
}

/// Junta duas ordens: vale a de quem reordenou; o que o outro lado acrescentou entra
/// depois do mesmo vizinho.
fn order(base: &[String], mine: &[String], theirs: &[String], rescued: impl Fn(&String) -> bool) -> Vec<String> {
    let keep = |k: &String| {
        let (b, m, t) = (base.contains(k), mine.contains(k), theirs.contains(k));
        (m && t) || (!b && (m || t)) || rescued(k)
    };
    let common = |list: &[String], other: &[String]| list.iter().filter(|k| other.contains(k)).cloned().collect::<Vec<_>>();
    let they_moved = common(theirs, base) != common(base, theirs);
    let (first, second) = if they_moved { (theirs, mine) } else { (mine, theirs) };
    let mut out: Vec<String> = first.iter().filter(|k| keep(k)).cloned().collect();
    for (i, k) in second.iter().enumerate() {
        if keep(k) && !out.contains(k) {
            let at = second[..i].iter().rev().find_map(|p| out.iter().position(|o| o == p)).map_or(0, |p| p + 1);
            out.insert(at, k.clone());
        }
    }
    out
}

/// Cada nó aparece exatamente uma vez na árvore. Quem ficou sem lugar volta para a pasta
/// em que estava ou, se ela não existe mais, para a raiz.
fn tidy(files: &mut Snapshot, sources: &[&Snapshot]) {
    fn walk(files: &mut Snapshot, path: &str, seen: &mut HashSet<Uuid>) {
        let Some(list) = files.get(path).map(|v| id_list(&v["items"])) else { return };
        let mut kept = vec![];
        for id in list {
            let exists = files.contains_key(&file("requests", id)) || files.contains_key(&file("folders", id));
            if exists && seen.insert(id) {
                kept.push(id);
            }
        }
        if let Some(v) = files.get_mut(path) {
            v["items"] = kept.iter().map(Uuid::to_string).collect();
        }
        for id in kept {
            walk(files, &file("folders", id), seen);
        }
    }
    let ids = |files: &Snapshot, kind: &str| -> Vec<Uuid> {
        files.keys().filter_map(|p| p.strip_prefix(kind)?.strip_prefix('/')?.strip_suffix(".json")?.parse().ok()).collect()
    };
    if !files.contains_key(ROOT) {
        files.insert(ROOT.into(), json!({"items": [], "environments": []}));
    }
    let mut seen = HashSet::new();
    walk(files, ROOT, &mut seen);

    let parent = |id: Uuid, files: &Snapshot| {
        sources.iter().find_map(|s| {
            s.iter().find_map(|(path, v)| {
                let folder: Uuid = path.strip_prefix("folders/")?.strip_suffix(".json")?.parse().ok()?;
                (files.contains_key(path) && id_list(&v["items"]).contains(&id)).then_some(folder)
            })
        })
    };
    let nodes: Vec<Uuid> = ids(files, "folders").into_iter().chain(ids(files, "requests")).collect();
    for node in nodes {
        while !seen.contains(&node) {
            // Sobe até a pasta perdida mais alta, para recolocar o ramo inteiro de uma vez.
            let (mut top, mut place, mut path) = (node, None, HashSet::from([node]));
            while let Some(p) = parent(top, files) {
                if seen.contains(&p) {
                    place = Some(p);
                    break;
                }
                if !path.insert(p) {
                    break;
                }
                top = p;
            }
            let target = place.map_or(ROOT.to_owned(), |p| file("folders", p));
            if let Some(list) = files.get_mut(&target).and_then(|v| v["items"].as_array_mut()) {
                list.push(top.to_string().into());
            }
            seen.insert(top);
            walk(files, &file("folders", top), &mut seen);
        }
    }

    for kind in ["environments", "suites", "protos"] {
        let existing = ids(files, kind);
        let Some(root) = files.get_mut(ROOT) else { continue };
        let mut list: Vec<Uuid> = id_list(&root[kind]).into_iter().filter(|id| existing.contains(id)).collect();
        for id in existing {
            if !list.contains(&id) {
                list.push(id);
            }
        }
        if kind != "environments" && list.is_empty() {
            root.as_object_mut().and_then(|o| o.shift_remove(kind));
        } else {
            root[kind] = list.iter().map(Uuid::to_string).collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn orders() {
        let o = |b: &[&str], m: &[&str], t: &[&str]| order(&strings(b), &strings(m), &strings(t), |_| false).join("");
        assert_eq!(o(&["a", "b", "c"], &["a", "x", "b", "c"], &["a", "b", "c", "y"]), "axbcy");
        assert_eq!(o(&["a", "b", "c"], &["a", "c"], &["c", "b", "a"]), "ca");
        assert_eq!(o(&["a", "b"], &["b", "a"], &["a", "b", "z"]), "bza");
        assert_eq!(o(&[], &["a"], &["b"]), "ba");
    }

    #[test]
    fn fields_and_rows_merge_apart() {
        let base = json!({"name": "a", "url": "u", "vars": [{"key": "x", "value": "1"}, {"key": "y", "value": "2"}]});
        let mine = json!({"name": "b", "url": "u", "vars": [{"key": "x", "value": "9"}, {"key": "y", "value": "2"}]});
        let theirs = json!({"name": "a", "url": "v", "vars": [{"key": "x", "value": "1"}, {"key": "z", "value": "3"}]});
        let mut fields = vec![];
        let out = value(&base, &mine, &theirs, Side::Mine, "", &mut fields);
        assert_eq!(out, json!({"name": "b", "url": "v", "vars": [{"key": "x", "value": "9"}, {"key": "z", "value": "3"}]}));
        assert!(fields.is_empty());

        let theirs = json!({"name": "c", "url": "u", "vars": []});
        assert_eq!(value(&base, &mine, &theirs, Side::Theirs, "", &mut fields)["name"], "c");
        assert_eq!(fields, [Field { name: "name".into(), mine: "b".into(), theirs: "c".into() }]);
    }
}
