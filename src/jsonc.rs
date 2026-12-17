//! JSON com comentários: `//` e `/* */` no corpo, removidos só no envio.

use std::borrow::Cow;
use std::ops::Range;

/// Onde estão os comentários. Textos entre aspas e `{{expressões}}` não contam.
pub fn comments(text: &str) -> Vec<Range<usize>> {
    let b = text.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let start = i;
        match (b[i], b.get(i + 1)) {
            (b'"', _) => i = string(b, i),
            (b'{', Some(b'{')) => i = text[i..].find("}}").map_or(i + 1, |n| i + n + 2),
            (b'/', Some(b'/')) => {
                i = text[i..].find('\n').map_or(b.len(), |n| i + n);
                // Um texto com fim de linha do Windows continua com ele.
                let end = if i < b.len() && b[i - 1] == b'\r' { i - 1 } else { i };
                out.push(start..end);
            }
            (b'/', Some(b'*')) => {
                i = text[i + 2..].find("*/").map_or(b.len(), |n| i + n + 4);
                out.push(start..i);
            }
            _ => i += 1,
        }
    }
    out
}

/// Fim do texto entre aspas que começa em `i`.
fn string(b: &[u8], mut i: usize) -> usize {
    i += 1;
    while i < b.len() && b[i] != b'"' {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    (i + 1).min(b.len())
}

/// Sem comentários, o texto não muda em nada. Com eles, sai também a vírgula que sobra
/// depois do último item, comum quando se comenta a linha seguinte.
pub fn strip(text: &str) -> Cow<'_, str> {
    let comments = comments(text);
    if comments.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for c in comments {
        out.push_str(text[at..c.start].trim_end_matches([' ', '\t']));
        at = c.end;
    }
    out.push_str(&text[at..]);

    let b = out.as_bytes();
    let mut commas = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' {
            i = string(b, i);
            continue;
        }
        if b[i] == b',' && b[i + 1..].iter().find(|c| !c.is_ascii_whitespace()).is_some_and(|c| matches!(c, b'}' | b']')) {
            commas.push(i);
        }
        i += 1;
    }
    for i in commas.into_iter().rev() {
        out.remove(i);
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_only_comments() {
        for same in ["", "{\"u\": \"http://h/*x*/\", \"b\": \"a\\\"//b\"}", "{\"a\": {{x // y}}, }", "é/é", "/", "\"abre // aspas"] {
            assert!(matches!(strip(same), Cow::Borrowed(s) if s == same), "{same}");
        }
        let text = "{\n  // um\n  \"a\": 1, // dois\n  /* três\n  \"x\": 0, */\n  \"u\": \"http://h\", /**/ \"c\": [1, 2, /* 3 */],\n  //\"d\": \"{{nada}}\"\n}";
        let v: serde_json::Value = serde_json::from_str(&strip(text)).unwrap();
        assert_eq!(v, serde_json::json!({"a": 1, "u": "http://h", "c": [1, 2]}));
        assert_eq!(strip("1 // é\r\n"), "1\r\n");
        assert_eq!(strip("1 /* sem fim é"), "1");
    }
}
