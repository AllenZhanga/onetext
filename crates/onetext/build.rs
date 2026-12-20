use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=../../packaging/windows/onetext.rc");
    println!("cargo:rerun-if-changed=../../assets/icons/onetext.ico");

    // Embed `onetext.ico` into the Windows PE executable resource table when building for Windows
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
        let rc_path = PathBuf::from("../../packaging/windows/onetext.rc");

        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
            let res_obj = out_dir.join("onetext_icon.o");
            if Command::new("x86_64-w64-mingw32-windres")
                .args([
                    rc_path.to_str().unwrap(),
                    "-O",
                    "coff",
                    "-o",
                    res_obj.to_str().unwrap(),
                ])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
                || Command::new("windres")
                    .args([
                        rc_path.to_str().unwrap(),
                        "-O",
                        "coff",
                        "-o",
                        res_obj.to_str().unwrap(),
                    ])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            {
                println!("cargo:rustc-link-arg={}", res_obj.display());
            } else {
                let res_file = out_dir.join("onetext.res");
                if Command::new("zig")
                    .args(["rc", "/fo", res_file.to_str().unwrap(), rc_path.to_str().unwrap()])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
                {
                    println!("cargo:rustc-link-arg={}", res_file.display());
                }
            }
        } else {
            let res_file = out_dir.join("onetext.res");
            if Command::new("rc.exe")
                .args(["/fo", res_file.to_str().unwrap(), rc_path.to_str().unwrap()])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            {
                println!("cargo:rustc-link-arg={}", res_file.display());
            }
        }
    }
}
