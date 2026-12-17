//! Ícone e versão no .exe; nos outros sistemas não há o que fazer.

fn main() {
    println!("cargo:rerun-if-changed=assets/requester.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new().set_icon("assets/requester.ico").compile().expect("assets/requester.ico");
}
