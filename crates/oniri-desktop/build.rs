// Script de build: incrusta icono y metadatos de versión en el .exe de Windows.
fn main() {
    println!("cargo:rerun-if-changed=assets/oniri.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/oniri.ico");
        res.set("ProductName", "Oniri");
        res.set("FileDescription", "Oniri — Estudio de Ilustración y Animación 2D");
        res.set("ProductVersion", &ver);
        res.set("FileVersion", &ver);
        if let Err(e) = res.compile() {
            println!("cargo:warning=no se pudo incrustar el icono: {e}");
        }
    }
}
