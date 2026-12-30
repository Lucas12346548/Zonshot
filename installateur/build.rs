//! L'installateur contient Zonshot.exe. Il faut donc compiler Zonshot avant.
use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // Le programme est dans target/<cible éventuelle>/<profil>. Selon la version de Rust,
    // OUT_DIR est à une profondeur différente : on remonte jusqu'au dossier qui contient « build ».
    let profile = out
        .ancestors()
        .skip_while(|p| p.file_name().is_none_or(|n| n != "build"))
        .nth(1)
        .expect("dossier de compilation")
        .to_path_buf();
    let exe = std::env::var("ZONSHOT_EXE").map(PathBuf::from).unwrap_or_else(|_| profile.join("zonshot.exe"));
    println!("cargo:rerun-if-env-changed=ZONSHOT_EXE");
    println!("cargo:rerun-if-changed={}", exe.display());
    println!("cargo:rerun-if-changed=assets");
    let data = std::fs::read(&exe)
        .unwrap_or_else(|_| panic!("{} est introuvable. Lance d'abord : cargo build --release", exe.display()));
    let inside = out.join("payload.exe");
    std::fs::write(&inside, data).unwrap();
    // Les bibliothèques demandées au démarrage viennent de Windows, jamais du dossier du programme.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("../assets/zonshot.ico", "1")
            .set_manifest_file("assets/installateur.manifest")
            .set("ProductName", "Zonshot")
            .set("CompanyName", "Lucas12346548")
            .set("LegalCopyright", "Lucas12346548, github.com/Lucas12346548/Zonshot")
            .set("FileDescription", "Installateur de Zonshot")
            .set("OriginalFilename", "Zonshot-Installateur.exe")
            .set_language(0x040C)
            // Zonshot.exe est rangé dans les ressources du fichier, comme le font les installateurs habituels.
            .append_rc_content(&format!("100 RCDATA \"{}\"", inside.display().to_string().replace('\\', "\\\\")));
        res.compile().expect("ressources Windows");
    }
}
