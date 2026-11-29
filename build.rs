fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    // Version de Cargo.toml inscrite dans les propriétés de l'exe
    let v = |k| format!("{k}={}", std::env::var(format!("CARGO_PKG_VERSION_{k}")).unwrap_or_else(|_| "0".into()));
    let macros = [format!("VER_{}", v("MAJOR")), format!("VER_{}", v("MINOR")), format!("VER_{}", v("PATCH"))];
    let _ = embed_resource::compile("assets/app.rc", &macros);
}
