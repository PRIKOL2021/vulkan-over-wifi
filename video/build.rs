use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var("TARGET").unwrap() != "x86_64-pc-windows-gnu" {
        return;
    }
    let (source,headers) = if env::var_os("CARGO_FEATURE_INTEL_QSV").is_some() {
        ("qsv.c","INTEL_MEDIA_HEADERS")
    } else {
        ("nvdec.c","NV_CODEC_HEADERS")
    };
    let sdk = PathBuf::from(env::var(headers).expect("Set codec header directory"));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed={source}");
    println!("cargo:rerun-if-env-changed={headers}");
    let status = Command::new("x86_64-w64-mingw32-gcc")
        .args(["-std=c11", "-O3", "-Wall", "-Wextra", "-Werror", "-I"])
        .arg(sdk).args(["-c", source, "-o"]).arg(out.join("decoder.o"))
        .status().unwrap();
    assert!(status.success());
    assert!(Command::new("x86_64-w64-mingw32-ar").arg("rcs").arg(out.join("libshim.a")).arg(out.join("decoder.o")).status().unwrap().success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=shim");
}
