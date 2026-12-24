use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=app.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{dir}/app.manifest");

        // Load DLLs from System32 only. The exe is run from Downloads, where anything may have put a dwmapi.dll.
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");

        let resources = Path::new(&std::env::var("OUT_DIR").unwrap()).join("app.res");
        std::fs::write(&resources, icon_resources(&std::fs::read("app.ico").unwrap())).unwrap();
        println!("cargo:rustc-link-arg-bins={}", resources.display());
    }
}

/// Turns an .ico file into a .res file, which the linker takes directly. The icon gets the id 1.
fn icon_resources(ico: &[u8]) -> Vec<u8> {
    const ICON: u16 = 3;
    const GROUP_ICON: u16 = 14;
    // Every .res file starts with an empty resource.
    let mut res = resource(0, 0, &[]);
    // The group is the .ico header, with ids where the file has offsets.
    let mut group = ico[..6].to_vec();
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    for (id, entry) in (1..=count).zip(ico[6..].chunks(16)) {
        let number = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
        let (len, start) = (number(8), number(12));
        res.extend(resource(ICON, id, &ico[start..start + len]));
        group.extend(&entry[..12]);
        group.extend(id.to_le_bytes());
    }
    res.extend(resource(GROUP_ICON, 1, &group));
    res
}

fn resource(kind: u16, id: u16, data: &[u8]) -> Vec<u8> {
    const HEADER_SIZE: u32 = 32;
    let mut res = Vec::new();
    res.extend((data.len() as u32).to_le_bytes());
    res.extend(HEADER_SIZE.to_le_bytes());
    // 0xFFFF says that a number follows, not a name.
    for part in [0xFFFF, kind, 0xFFFF, id] {
        res.extend(part.to_le_bytes());
    }
    // Versions, flags and language, all unused.
    res.resize(HEADER_SIZE as usize, 0);
    res.extend(data);
    res.resize(res.len().next_multiple_of(4), 0);
    res
}
