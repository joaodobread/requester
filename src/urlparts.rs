//! Divide a URL digitada sem se confundir com `?`, `&` e `/` dentro de `{{ }}`,
//! e mantém a tabela de parâmetros sincronizada com ela.

use crate::model::{KeyValue, Request};
use crate::vars::{Segment, parse};

/// Posição do primeiro caractere de `set` fora de expressões.
fn find_outside(text: &str, set: &[char]) -> Option<usize> {
    let mut at = 0;
    for seg in parse(text, true) {
        match seg {
            Segment::Literal(s) => {
                if let Some(i) = s.find(set) {
                    return Some(at + i);
                }
                at += s.len();
            }
            Segment::Expr { raw, .. } => at += raw.len(),
        }
    }
    None
}

/// (base, query sem `?`, fragmento com `#`)
pub fn split(url: &str) -> (&str, Option<&str>, &str) {
    let (rest, fragment) = match find_outside(url, &['#']) {
        Some(i) => url.split_at(i),
        None => (url, ""),
    };
    match find_outside(rest, &['?']) {
        Some(i) => (&rest[..i], Some(&rest[i + 1..]), fragment),
        None => (rest, None, fragment),
    }
}

pub fn query_pairs(query: &str) -> Vec<(&str, Option<&str>)> {
    let mut out = vec![];
    let mut rest = Some(query);
    while let Some(text) = rest {
        let pair = match find_outside(text, &['&']) {
            Some(i) => {
                rest = Some(&text[i + 1..]);
                &text[..i]
            }
            None => {
                rest = None;
                text
            }
        };
        if !pair.is_empty() {
            out.push(match find_outside(pair, &['=']) {
                Some(i) => (&pair[..i], Some(&pair[i + 1..])),
                None => (pair, None),
            });
        }
    }
    out
}

/// Quebra um trecho literal da base em textos e nomes de parâmetros (`/:id`).
pub fn path_pieces(literal: &str) -> Vec<(&str, bool)> {
    let mut out = vec![];
    let mut start = 0;
    let mut from = 0;
    while let Some(i) = literal[from..].find("/:").map(|i| i + from + 2) {
        let len = literal[i..].find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')).unwrap_or(literal.len() - i);
        if len > 0 {
            out.push((&literal[start..i - 1], false));
            out.push((&literal[i..i + len], true));
            start = i + len;
        }
        from = i + len;
    }
    out.push((&literal[start..], false));
    out
}

/// Parâmetros nomeados presentes na URL, sem repetição e em ordem.
pub fn path_param_names(url: &str) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    for seg in parse(split(url).0, true) {
        if let Segment::Literal(s) = seg {
            for (name, is_param) in path_pieces(s) {
                if is_param && !names.iter().any(|n| n == name) {
                    names.push(name.to_owned());
                }
            }
        }
    }
    names
}

/// Depois de editar a URL: refaz as linhas habilitadas, preservando as desabilitadas no lugar.
pub fn params_from_url(request: &mut Request) {
    let pairs = split(&request.url).1.map(query_pairs).unwrap_or_default();
    let mut fresh = pairs.into_iter().map(|(k, v)| KeyValue::new(k, v.unwrap_or_default()));
    let mut out = vec![];
    for old in std::mem::take(&mut request.params) {
        if !old.enabled {
            out.push(old);
        } else if let Some(kv) = fresh.next() {
            out.push(kv);
        }
    }
    out.extend(fresh);
    request.params = out;
}

/// Depois de editar a tabela: reescreve a query da URL.
pub fn url_from_params(request: &mut Request) {
    let protect = |s: &str, extra: &[(char, &str)]| -> String {
        parse(s, true)
            .into_iter()
            .map(|seg| match seg {
                Segment::Expr { raw, .. } => raw.to_owned(),
                Segment::Literal(t) => {
                    let mut t = t.replace('&', "%26").replace('#', "%23");
                    for (c, to) in extra {
                        t = t.replace(*c, to);
                    }
                    t
                }
            })
            .collect()
    };
    let query: Vec<String> = request
        .params
        .iter()
        .filter(|p| p.enabled && !p.is_blank())
        .map(|p| {
            let key = protect(&p.key, &[('=', "%3D")]);
            if p.value.is_empty() { key } else { format!("{key}={}", protect(&p.value, &[])) }
        })
        .collect();
    let (base, _, fragment) = split(&request.url);
    request.url =
        if query.is_empty() { format!("{base}{fragment}") } else { format!("{base}?{}{fragment}", query.join("&")) };
}

/// Garante uma linha para cada parâmetro nomeado; valores de nomes removidos são
/// mantidos guardados para não sumirem enquanto a URL é editada.
pub fn sync_path_params(request: &mut Request) {
    let names = path_param_names(&request.url);
    request.path_params.retain(|p| !p.value.is_empty() || names.contains(&p.key));
    for name in names {
        if !request.path_params.iter().any(|p| p.key == name) {
            request.path_params.push(KeyValue::new(name, ""));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_around_expressions() {
        let (b, q, f) = split("{{h}}/a?d={{$futureDate(1d, %d?%m&%Y)}}&x#frag");
        assert_eq!((b, f), ("{{h}}/a", "#frag"));
        assert_eq!(query_pairs(q.unwrap()), [("d", Some("{{$futureDate(1d, %d?%m&%Y)}}")), ("x", None)]);
    }

    #[test]
    fn named_path_params() {
        assert_eq!(path_param_names("http://h:80/u/:id/p/:post_id.json?x=/:no"), ["id", "post_id"]);
        assert!(path_param_names("https://h/a:b").is_empty());
    }

    #[test]
    fn table_and_url_stay_in_sync() {
        let mut r = Request { url: "h/x?a=1&b=2#f".into(), ..Default::default() };
        params_from_url(&mut r);
        r.params[0].enabled = false;
        r.params[1].value = "2&3".into();
        url_from_params(&mut r);
        assert_eq!(r.url, "h/x?b=2%263#f");
        r.url = "h/x?b=9&c=1".into();
        params_from_url(&mut r);
        assert_eq!(r.params.iter().map(|p| (p.enabled, p.key.as_str())).collect::<Vec<_>>(), [
            (false, "a"),
            (true, "b"),
            (true, "c")
        ]);
    }
}
