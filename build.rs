use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rerun-if-changed=memfree.manifest");
    println!("cargo::rerun-if-changed=memfree.ico");

    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR missing"));
    let manifest = root.join("memfree.manifest");
    let res = build_icon_res(&root.join("memfree.ico"));

    println!("cargo::rustc-link-arg-bin=memfree={}", res.display());
    println!("cargo::rustc-link-arg-bin=memfree=/MANIFEST:EMBED");
    println!(
        "cargo::rustc-link-arg-bin=memfree=/MANIFESTINPUT:{}",
        manifest.display()
    );
}

fn build_icon_res(ico_path: &Path) -> PathBuf {
    let ico = fs::read(ico_path).expect("failed to read memfree.ico");
    assert!(ico.len() >= 6, "invalid memfree.ico header");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert!(count > 0 && ico.len() >= 6 + count * 16, "invalid memfree.ico entries");

    let mut res = Vec::with_capacity(ico.len() + 256);
    push_resource(&mut res, 0, 0, 0, &[]);

    let mut group = Vec::with_capacity(6 + count * 14);
    group.extend_from_slice(&ico[..6]);

    for index in 0..count {
        let entry = &ico[6 + index * 16..6 + (index + 1) * 16];
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let end = offset.checked_add(size).expect("icon entry overflow");
        assert!(end <= ico.len(), "icon entry out of bounds");
        let icon_id = (index + 1) as u16;
        push_resource(&mut res, 3, icon_id, 0x1010, &ico[offset..end]);
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&icon_id.to_le_bytes());
    }
    push_resource(&mut res, 14, 1, 0x1030, &group);

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR missing")).join("memfree.res");
    fs::write(&out, res).expect("failed to write memfree.res");
    out
}

fn push_resource(out: &mut Vec<u8>, res_type: u16, res_id: u16, flags: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}
