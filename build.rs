fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    // Version de Cargo.toml inscrite dans les propriétés de l'exe
    let v = |k| format!("{k}={}", std::env::var(format!("CARGO_PKG_VERSION_{k}")).unwrap_or_else(|_| "0".into()));
    let macros = [format!("VER_{}", v("MAJOR")), format!("VER_{}", v("MINOR")), format!("VER_{}", v("PATCH"))];
    // Ressources obligatoires : sans elles, l'exe perdrait son manifeste (chemins longs, droits, DPI) et sa version
    if let Err(e) = embed_resource::compile("assets/app.rc", &macros).manifest_required() {
        panic!("Ressources de l'exécutable (icône, manifeste, version) non compilées : {e}");
    }
}
