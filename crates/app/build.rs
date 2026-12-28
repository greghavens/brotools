//! Give the Windows programs their icon. Other systems package it separately.
//! Refuse an ASIO build without a chosen SDK.
use std::{env, fs, path::PathBuf};

const ICON: &str = "../../assets/brand/brotools.ico";

fn main() {
    println!("cargo:rerun-if-changed={ICON}");
    println!("cargo:rerun-if-env-changed=CPAL_ASIO_DIR");
    let target = |key: &str| env::var(key).unwrap_or_default();
    // Accepted limitation: asio-sys downloads an SDK when CPAL_ASIO_DIR is unset.
    // .cargo/config.toml sets it, but Cargo reads that only for builds started
    // inside the repository. Elsewhere the download can come before this check,
    // which still refuses the build. Not worth a fork of asio-sys.
    if target("CARGO_CFG_TARGET_OS") == "windows"
        && env::var_os("CARGO_FEATURE_ASIO").is_some()
        && !PathBuf::from(target("CPAL_ASIO_DIR")).is_dir()
    {
        panic!("set CPAL_ASIO_DIR to the ASIO SDK folder, or build without the asio feature");
    }
    if target("CARGO_CFG_TARGET_OS") != "windows" || target("CARGO_CFG_TARGET_ENV") != "msvc" {
        return;
    }
    let icon = fs::read(ICON).expect("read the application icon");
    let out = PathBuf::from(target("OUT_DIR")).join("brotools.res");
    fs::write(&out, resources(&icon)).expect("write the icon resource");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

/// Pack an .ico as compiled resources: each picture, then the group naming them.
fn resources(ico: &[u8]) -> Vec<u8> {
    let long = |at: usize| u32::from_le_bytes(ico[at..at + 4].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut out = Vec::new();
    entry(&mut out, 0, 0, &[]);
    let mut group = ico[..6].to_vec();
    for id in 1..=count {
        let at = 6 + 16 * usize::from(id - 1);
        let (size, offset) = (long(at + 8), long(at + 12));
        entry(&mut out, 3, id, &ico[offset..offset + size]);
        group.extend(&ico[at..at + 12]);
        group.extend(id.to_le_bytes());
    }
    entry(&mut out, 14, 1, &group);
    out
}

fn entry(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for number in [0xffff, kind, 0xffff, id] {
        out.extend(number.to_le_bytes());
    }
    out.extend([0; 16]);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}
