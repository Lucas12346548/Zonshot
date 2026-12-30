fn main() {
    println!("cargo:rerun-if-changed=assets/zonshot.ico");
    println!("cargo:rerun-if-changed=assets/zonshot.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Les bibliothèques demandées au démarrage viennent de Windows, jamais du dossier du programme.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id("assets/zonshot.ico", "1")
        .set_manifest_file("assets/zonshot.manifest")
        .set("ProductName", "Zonshot")
        .set("CompanyName", "Lucas12346548")
        .set("LegalCopyright", "Lucas12346548, github.com/Lucas12346548/Zonshot")
        .set("FileDescription", "Zonshot")
        .set("OriginalFilename", "Zonshot.exe")
        .set_language(0x040C);
    res.compile().expect("ressources Windows");
}
