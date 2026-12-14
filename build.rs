use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("x86_64")
    {
        return Ok(());
    }

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    // In Cargo's shared target and build directory, the profile is above `build`.
    let profile_dir = out_dir
        .ancestors()
        .find(|path| path.file_name().is_some_and(|name| name == "build"))
        .and_then(|path| path.parent())
        .ok_or_else(|| {
            io::Error::other(format!(
                "Cannot locate the Cargo profile directory from {}",
                out_dir.display()
            ))
        })?;
    let vendor = Path::new("vendor/7zip-x64");

    for (directory, name) in [
        (Path::new("."), "LICENSE"),
        (vendor, "7z.dll"),
        (vendor, "7-Zip-License.txt"),
        (vendor, "7-Zip-LGPL-2.1.txt"),
        (vendor, "7-Zip-NOTICE.txt"),
        (vendor, "7-Zip-ZS-src.tar.gz"),
    ] {
        let source = directory.join(name);
        let destination = profile_dir.join(name);
        println!("cargo::rerun-if-changed={}", source.display());
        println!("cargo::rerun-if-changed={}", destination.display());

        let bytes = fs::read(&source).inspect_err(|_| {
            println!("cargo::error=Cannot read bundled file {}", source.display());
        })?;
        match fs::read(&destination) {
            Ok(existing) if existing == bytes => continue,
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                println!("cargo::error=Cannot read {}", destination.display());
                return Err(error);
            }
            _ => {}
        }

        let staged = out_dir.join(name);
        fs::copy(&source, &staged)
            .and_then(|_| fs::rename(staged, &destination))
            .inspect_err(|_| {
                println!(
                    "cargo::error=Cannot place {} beside the executable",
                    destination.display()
                );
            })?;
    }

    Ok(())
}
