//! Os cookies que os servidores deixam. Ficam só na memória, até fechar o app.

use cookie_store::{CookieDomain, CookieExpiration, CookieStore, RawCookie};
use reqwest::header::HeaderValue;
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

#[derive(Default)]
pub struct Jar(RwLock<CookieStore>);

/// Um cookie como a tela mostra.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Sem o ponto do começo. `subdomains` diz se vale também para eles.
    pub domain: String,
    pub subdomains: bool,
    pub path: String,
    pub name: String,
    pub value: String,
    /// Segundos Unix; `None` termina com a sessão.
    pub expires: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
}

impl Entry {
    pub fn key(&self) -> (String, String, String) {
        (self.domain.clone(), self.path.clone(), self.name.clone())
    }
}

impl Jar {
    fn read(&self) -> RwLockReadGuard<'_, CookieStore> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, CookieStore> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Por domínio e nome.
    pub fn list(&self) -> Vec<Entry> {
        let mut out: Vec<Entry> = self
            .read()
            .iter_unexpired()
            .map(|c| {
                let (domain, subdomains) = match &c.domain {
                    CookieDomain::Suffix(d) => (d.clone(), true),
                    CookieDomain::HostOnly(d) => (d.clone(), false),
                    _ => (String::new(), false),
                };
                let expires = match c.expires {
                    CookieExpiration::AtUtc(t) => Some(t.unix_timestamp()),
                    CookieExpiration::SessionEnd => None,
                };
                Entry {
                    domain,
                    subdomains,
                    path: String::from(&c.path),
                    name: c.name().to_owned(),
                    value: c.value().to_owned(),
                    expires,
                    secure: c.secure().unwrap_or(false),
                    http_only: c.http_only().unwrap_or(false),
                }
            })
            .collect();
        out.sort_by(|a, b| (&a.domain, &a.name, &a.path).cmp(&(&b.domain, &b.name, &b.path)));
        out
    }

    /// Troca só o valor; prazo, caminho e o resto continuam.
    pub fn set_value(&self, (domain, path, name): &(String, String, String), value: &str) -> bool {
        let mut store = self.write();
        let Some(old) = store.get_any(domain, path, name).cloned() else { return false };
        let Ok(url) = url::Url::parse(&format!("https://{domain}{path}")) else { return false };
        let mut raw: RawCookie<'static> = RawCookie::clone(&old);
        raw.set_value(value.to_owned());
        if matches!(old.domain, CookieDomain::Suffix(_)) {
            raw.set_domain(domain.clone());
        }
        raw.set_path(path.clone());
        store.remove(domain, path, name);
        store.insert_raw(&raw, &url).is_ok()
    }

    pub fn remove(&self, (domain, path, name): &(String, String, String)) {
        self.write().remove(domain, path, name);
    }

    pub fn clear(&self) {
        self.write().clear();
    }

    /// Nome e valor dos que iriam para este endereço.
    pub fn values(&self, url: &url::Url) -> Vec<(String, String)> {
        self.read().get_request_values(url).map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
    }
}

impl reqwest::cookie::CookieStore for Jar {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &url::Url) {
        let cookies = headers.filter_map(|h| h.to_str().ok()).filter_map(|h| RawCookie::parse(h.to_owned()).ok());
        self.write().store_response_cookies(cookies, url);
    }

    fn cookies(&self, url: &url::Url) -> Option<HeaderValue> {
        let text = self.values(url).iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
        if text.is_empty() { None } else { HeaderValue::from_str(&text).ok() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::cookie::CookieStore as _;

    fn receive(jar: &Jar, url: &str, headers: &[&str]) {
        let headers: Vec<_> = headers.iter().map(|h| HeaderValue::from_str(h).unwrap()).collect();
        jar.set_cookies(&mut headers.iter(), &url.parse().unwrap());
    }

    fn sent(jar: &Jar, url: &str) -> String {
        // A ordem entre domínios diferentes não é fixa.
        let header = jar.cookies(&url.parse().unwrap()).map(|h| h.to_str().unwrap().to_owned()).unwrap_or_default();
        let mut parts: Vec<_> = header.split("; ").collect();
        parts.sort_unstable();
        parts.join("; ")
    }

    #[test]
    fn list_edit_and_remove() {
        let jar = Jar::default();
        receive(&jar, "https://api.loja.com/v1/login", &["sessao=abc; Path=/; HttpOnly; Secure", "tema=escuro; Domain=loja.com; Path=/; Max-Age=3600", "velho=x; Max-Age=0"]);
        let list = jar.list();
        assert_eq!(list.iter().map(|c| (c.domain.as_str(), c.name.as_str(), c.subdomains)).collect::<Vec<_>>(), [("api.loja.com", "sessao", false), ("loja.com", "tema", true)]);
        assert!(list[0].http_only && list[0].secure && list[0].expires.is_none() && list[1].expires.is_some());
        assert_eq!(sent(&jar, "https://api.loja.com/x"), "sessao=abc; tema=escuro");

        assert!(jar.set_value(&list[0].key(), "novo"));
        assert!(jar.set_value(&list[1].key(), "claro"));
        let after = jar.list();
        assert_eq!((after[0].value.as_str(), after[1].value.as_str()), ("novo", "claro"));
        assert_eq!((after[0].http_only, after[1].subdomains, after[1].expires), (true, true, list[1].expires), "o resto continua");
        assert_eq!(sent(&jar, "https://www.loja.com/"), "tema=claro");

        jar.remove(&after[1].key());
        assert_eq!(sent(&jar, "https://api.loja.com/x"), "sessao=novo");
        assert!(!jar.set_value(&after[1].key(), "y"), "já não existe");
        jar.clear();
        assert!(jar.list().is_empty() && sent(&jar, "https://api.loja.com/").is_empty());
    }
}
