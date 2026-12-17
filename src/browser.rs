//! Entrega uma resposta ao navegador por um endereço local, só enquanto o app está aberto.
//! Um arquivo não serviria: o Firefox do Ubuntu, por exemplo, não lê `/tmp` nem pastas ocultas.

use crate::page;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use uuid::Uuid;

const KEPT: usize = 10;

struct Item {
    id: Uuid,
    kind: String,
    body: Vec<u8>,
}

#[derive(Default)]
pub struct Shelf {
    port: Option<u16>,
    items: Arc<Mutex<VecDeque<Item>>>,
}

/// O navegador sabe mostrar?
pub fn shows(content_type: &str) -> bool {
    let kind = content_type.split(';').next().unwrap_or_default().trim().to_lowercase();
    matches!(kind.as_str(), "text/html" | "application/xhtml+xml" | "application/pdf" | "application/xml" | "text/xml") || kind.starts_with("image/")
}

impl Shelf {
    /// Endereço com um código que não dá para adivinhar, para outros programas não o encontrarem.
    pub fn put(&mut self, content_type: &str, body: &[u8], from: &str) -> std::io::Result<String> {
        let port = match self.port {
            Some(p) => p,
            None => self.serve()?,
        };
        let html = content_type.to_lowercase().contains("html");
        let body = if html { page::with_base(body, from) } else { body.to_vec() };
        let kind = content_type.chars().filter(|c| !c.is_control()).collect();
        let item = Item { id: Uuid::new_v4(), kind, body };
        let url = format!("http://127.0.0.1:{port}/{}", item.id);
        let mut items = self.items.lock().unwrap_or_else(PoisonError::into_inner);
        items.push_back(item);
        if items.len() > KEPT {
            items.pop_front();
        }
        Ok(url)
    }

    fn serve(&mut self) -> std::io::Result<u16> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let items = self.items.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let items = items.clone();
                std::thread::spawn(move || answer(s, &items));
            }
        });
        self.port = Some(port);
        Ok(port)
    }
}

fn answer(mut s: TcpStream, items: &Mutex<VecDeque<Item>>) -> Option<()> {
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let (mut head, mut buf) = (vec![], [0; 2048]);
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 32 * 1024 {
        match s.read(&mut buf) {
            Ok(n @ 1..) => head.extend(&buf[..n]),
            _ => return None,
        }
    }
    let head = String::from_utf8_lossy(&head);
    let id = head.strip_prefix("GET /").and_then(|h| h.split([' ', '?']).next()).and_then(|id| id.parse::<Uuid>().ok());
    let found = id.and_then(|id| {
        let items = items.lock().unwrap_or_else(PoisonError::into_inner);
        items.iter().find(|i| i.id == id).map(|i| (i.kind.clone(), i.body.clone()))
    });
    let Some((kind, body)) = found else {
        return s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok();
    };
    // A página roda isolada, sem enxergar este endereço. O leitor de PDF não aceita a restrição.
    let sandbox = if kind.to_lowercase().contains("pdf") { "" } else { "Content-Security-Policy: sandbox allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox\r\n" };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{sandbox}X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).and_then(|()| s.write_all(&body)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(url: &str) -> String {
        let (host, path) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
        let mut s = TcpStream::connect(host).unwrap();
        write!(s, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        let mut out = vec![];
        s.read_to_end(&mut out).unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn only_the_address_given_opens() {
        let mut shelf = Shelf::default();
        let url = shelf.put("text/html; charset=utf-8", b"<head><p>oi", "https://h.com/a").unwrap();
        let got = get(&url);
        assert!(got.contains("Content-Type: text/html; charset=utf-8\r\n") && got.contains("sandbox") && got.ends_with("<head><base href=\"https://h.com/a\"><p>oi"), "{got}");
        assert!(get(&format!("{}/", url.rsplit_once('/').unwrap().0)).starts_with("HTTP/1.1 404"));
        let pdf = shelf.put("application/pdf", b"%PDF", "").unwrap();
        assert!(!get(&pdf).contains("sandbox") && get(&pdf).ends_with("%PDF"));
        for _ in 0..KEPT {
            shelf.put("image/png", b"x", "").unwrap();
        }
        assert!(get(&url).starts_with("HTTP/1.1 404"), "os antigos saem da memória");
    }
}
