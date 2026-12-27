use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var_os("CARGO_FEATURE_CODEC_LAB").is_none() {
        return;
    }
    println!("cargo:rerun-if-env-changed=VULKAN_WIFI_SDK");
    let sdk = PathBuf::from(env::var_os("VULKAN_WIFI_SDK").unwrap_or_else(|| "/usr".into()))
        .canonicalize().expect("VULKAN_WIFI_SDK should contain include/ and lib/");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=codec_shim.c");
    let status = Command::new("cc")
        .args(["-std=c11", "-O3", "-Wall", "-Wextra", "-Werror", "-fPIC", "-I"])
        .arg(sdk.join("include"))
        .arg("-I").arg(sdk.join("include/x86_64-linux-gnu"))
        .args(["-c", "codec_shim.c", "-o"]).arg(out.join("codec.o"))
        .status().unwrap();
    assert!(status.success());
    assert!(Command::new("ar").arg("rcs").arg(out.join("libcodecshim.a")).arg(out.join("codec.o")).status().unwrap().success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-search=native={}", sdk.join("lib/x86_64-linux-gnu").display());
    println!("cargo:rustc-link-lib=static=codecshim");
    println!("cargo:rustc-link-lib=static=turbojpeg");
    for lib in ["libavcodec.so.61","libavutil.so.59","libyuv.so.0"] {
        println!("cargo:rustc-link-lib=dylib:+verbatim={lib}");
    }
}
