use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let nspire_src = manifest_dir.join("c_src");

    assert!(
        nspire_src.exists(),
        "Sources c_src introuvables: {}",
        nspire_src.display()
    );

    // Les .c/.cpp vivent a la racine de c_src et dans services/ : deux
    // read_dir suffisent, pas de globwalk. (api/ ne contient que des .h.)
    let mut files: Vec<PathBuf> = Vec::new();
    for dir in [&nspire_src, &nspire_src.join("services")] {
        let mut part: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .map(|ext| ext == "c" || ext == "cpp")
                        .unwrap_or(false)
            })
            .collect();
        part.sort();
        files.append(&mut part);
    }
    for path in &files {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let mut cfg = cc::Build::new();
    if let Some(include) = std::env::var_os("DEP_USB_1.0_INCLUDE") {
        cfg.include(include);
    }
    cfg.files(files)
        .include(&nspire_src)
        .include(nspire_src.join("services"))
        .include(nspire_src.join("api"))
        .warnings(false)
        .compile("nspire");
}
