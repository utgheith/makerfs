// makerfs.toml, every setting's default (see src/main.rs, settings), put
// beside the program built: target/PROFILE/makerfs.toml, where makerfs
// looks for it. OUT_DIR is below target/PROFILE/build/, as
// build/makerfs-HASH/out (cargo till 1.99) or build/makerfs/HASH/out (cargo
// 1.100's layout): the parent of the nearest build/ above it, either way.
fn main() {
    println!("cargo::rerun-if-changed=makerfs.toml");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let profile = out
        .ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == "build"))
        .and_then(|b| b.parent())
        .expect("OUT_DIR isn't below target/PROFILE/build/");
    std::fs::copy("makerfs.toml", profile.join("makerfs.toml")).expect("copying makerfs.toml");
}
