use std::{env, fs, io, path::PathBuf};

fn bundle_plugins() -> io::Result<()> {
    println!("cargo:rerun-if-changed=../../plugins");
    let mut sources = Vec::new();
    for entry in fs::read_dir("../../plugins")? {
        let entry = entry?;
        let folder = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type()?.is_dir() || folder.starts_with('.') {
            continue;
        }
        let file = entry.path().join("index.js");
        if !file.is_file() {
            continue;
        }
        let meta = file.symlink_metadata()?;
        if !meta.is_file() || meta.len() > 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Expected regular plugin script under 1 MiB",
            ));
        }
        let code = fs::read_to_string(file)?;
        sources.push(format!("({folder:?}, {code:?})"));
    }
    sources.sort();
    let target = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("plugin_sources.rs");
    fs::write(target, format!("&[{}]", sources.join(",")))
}

fn main() -> io::Result<()> {
    bundle_plugins()?;
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../icons/audexis.ico");
    winresource::WindowsResource::new()
        .set_icon("../../icons/audexis.ico")
        .set("ProductName", "Audexis")
        .set("FileDescription", "Audexis")
        .compile()
}
