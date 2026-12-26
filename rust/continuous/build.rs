// Resolve only the three built-in manifests. Local additions and private
// libraries are never scanned or included in release binaries.
use std::{env, fmt::Write, fs, path::PathBuf};
fn main() {
    // Only development builds pin a local interpreter for the old CLI fixture.
    if env::var_os("CARGO_FEATURE_NODE_FIXTURES").is_some() {
        println!("cargo:rerun-if-env-changed=PATH");
        let node = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .map(|dir| dir.join("node"))
            .find(|path| path.is_absolute() && path.is_file())
            .expect("node-fixtures requires Node.js on PATH at build time");
        println!("cargo:rustc-env=HAKIMI_FIXTURE_NODE={}", node.display());
    }
    // Keep the desktop matcher, never the legacy executable or hook command.
    println!("cargo:rerun-if-changed=../../hooks.json");
    let hooks: serde_json::Value =
        serde_json::from_slice(&fs::read("../../hooks.json").unwrap()).unwrap();
    let matcher = hooks["qq-cat-client-sandbox"]["PreToolUse"][0]["matcher"]
        .as_str()
        .unwrap();
    assert!(!matcher.contains(['\r', '\n']));
    println!("cargo:rustc-env=HAKIMI_HOOK_MATCHER={matcher}");
    let mut table = String::from("fn bundled(id:&str)->Option<&'static [u8]>{match id{\n");
    for pack in ["gemini-neko", "hakimi", "gemini-flash"] {
        let path = PathBuf::from("../../assets/stickers").join(pack);
        let manifest = path.join("pack-meta.json");
        println!("cargo:rerun-if-changed={}", manifest.display());
        let meta: serde_json::Value = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
        for name in meta["items"].as_object().unwrap().keys() {
            if name.contains(['/', '\\'])
                || name.contains("..")
                || !(name.ends_with(".png") || name.ends_with(".jpg"))
            {
                continue;
            }
            let image = path.join(name);
            println!("cargo:rerun-if-changed={}", image.display());
            if !image
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 1536 * 1024)
            {
                continue;
            }
            writeln!(
                table,
                "{:?} => Some(include_bytes!({:?})),",
                format!("local:{pack}/{name}"),
                image.canonicalize().unwrap()
            )
            .unwrap();
        }
    }
    table.push_str("_=>None}}");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("stickers.rs"),
        table,
    )
    .unwrap()
}
