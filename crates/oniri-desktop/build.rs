// Script de build: incrusta el icono de la aplicación en el .exe de Windows.
fn main() {
    println!("cargo:rerun-if-changed=assets/oniri.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/oniri.ico");
        res.set("ProductName", "Oniri");
        if let Err(e) = res.compile() {
            println!("cargo:warning=no se pudo incrustar el icono: {e}");
        }
    }
}
