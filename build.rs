// Menanam ikon aplikasi ke resource PE di Windows tanpa butuh windres/rc.exe:
// build script merakit COFF object berisi section `.rsrc` (RT_ICON + RT_GROUP_ICON)
// dari assets/icon.ico lalu memberikannya ke linker.
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let (machine, reloc_type): (u16, u16) = match arch.as_str() {
        "x86_64" => (0x8664, 0x0003),
        "x86" => (0x014c, 0x0007),
        "aarch64" => (0xaa64, 0x0002),
        _ => return,
    };
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = fs::read(root.join("assets").join("icon.ico")).expect("assets/icon.ico");
    let obj = resource_object(&ico, machine, reloc_type);
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("mclight_icon.o");
    fs::write(&out, obj).expect("tulis mclight_icon.o");
    println!("cargo:rustc-link-arg={}", out.display());
}

struct IcoEntry {
    w: u8,
    h: u8,
    colors: u8,
    planes: u16,
    bits: u16,
    data: Vec<u8>,
}

fn parse_ico(ico: &[u8]) -> Vec<IcoEntry> {
    assert!(ico.len() >= 6 && ico[2] == 1, "bukan file .ico");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let e = &ico[6 + i * 16..6 + (i + 1) * 16];
        let bytes = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let off = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        let end = off.checked_add(bytes).expect("ico offset");
        out.push(IcoEntry {
            w: e[0],
            h: e[1],
            colors: e[2],
            planes: u16::from_le_bytes([e[4], e[5]]),
            bits: u16::from_le_bytes([e[6], e[7]]),
            data: ico[off..end].to_vec(),
        });
    }
    out
}

fn put_u16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_dir(buf: &mut [u8], off: usize, entries: &[(u32, u32)]) {
    put_u16(buf, off + 14, entries.len() as u16);
    for (i, (id, target)) in entries.iter().enumerate() {
        let p = off + 16 + i * 8;
        put_u32(buf, p, *id);
        put_u32(buf, p + 4, *target);
    }
}

/// Susun isi section `.rsrc`: direktori resource 3 level (tipe -> id -> bahasa)
/// plus IMAGE_RESOURCE_DATA_ENTRY per blob; RVA blob diisi addend untuk relokasi.
fn rsrc_section(ico: &[u8]) -> (Vec<u8>, Vec<u32>) {
    let entries = parse_ico(ico);
    let n = entries.len();

    let mut grp = Vec::new();
    grp.extend_from_slice(&0u16.to_le_bytes());
    grp.extend_from_slice(&1u16.to_le_bytes());
    grp.extend_from_slice(&(n as u16).to_le_bytes());
    for (i, e) in entries.iter().enumerate() {
        grp.push(e.w);
        grp.push(e.h);
        grp.push(e.colors);
        grp.push(0);
        grp.extend_from_slice(&e.planes.to_le_bytes());
        grp.extend_from_slice(&e.bits.to_le_bytes());
        grp.extend_from_slice(&(e.data.len() as u32).to_le_bytes());
        grp.extend_from_slice(&((i + 1) as u16).to_le_bytes());
    }

    const SUBDIR: u32 = 0x8000_0000;
    let root_off = 0usize;
    let type_icon_off = 16 + 2 * 8;
    let type_group_off = type_icon_off + 16 + n * 8;
    let data_entries_off = type_group_off + 16 + 8;
    let blobs_off = data_entries_off + (n + 1) * 16;

    let mut icon_off = Vec::with_capacity(n);
    let mut cur = blobs_off;
    for e in &entries {
        icon_off.push(cur);
        cur += e.data.len();
        cur = (cur + 3) & !3;
    }
    let group_off = cur;
    let total = group_off + grp.len();

    let mut buf = vec![0u8; total];
    let mut relocs = Vec::with_capacity(n + 1);

    let root: Vec<(u32, u32)> = vec![
        (3, SUBDIR | type_icon_off as u32),
        (14, SUBDIR | type_group_off as u32),
    ];
    put_dir(&mut buf, root_off, &root);

    let icon_dir: Vec<(u32, u32)> = (0..n)
        .map(|i| ((i + 1) as u32, (data_entries_off + i * 16) as u32))
        .collect();
    put_dir(&mut buf, type_icon_off, &icon_dir);

    let group_dir: Vec<(u32, u32)> = vec![(1, (data_entries_off + n * 16) as u32)];
    put_dir(&mut buf, type_group_off, &group_dir);

    for (i, e) in entries.iter().enumerate() {
        let de = data_entries_off + i * 16;
        relocs.push(de as u32);
        put_u32(&mut buf, de, icon_off[i] as u32);
        put_u32(&mut buf, de + 4, e.data.len() as u32);
        buf[icon_off[i]..icon_off[i] + e.data.len()].copy_from_slice(&e.data);
    }
    let de = data_entries_off + n * 16;
    relocs.push(de as u32);
    put_u32(&mut buf, de, group_off as u32);
    put_u32(&mut buf, de + 4, grp.len() as u32);
    buf[group_off..group_off + grp.len()].copy_from_slice(&grp);

    (buf, relocs)
}

fn resource_object(ico: &[u8], machine: u16, reloc_type: u16) -> Vec<u8> {
    let (rsrc, relocs) = rsrc_section(ico);

    let raw_ptr = 60usize; // 20 header + 40 section header, sudah kelipatan 4
    let reloc_ptr = raw_ptr + rsrc.len();
    let sym_ptr = reloc_ptr + relocs.len() * 10;
    let strtab_ptr = sym_ptr + 18;

    let mut out = Vec::with_capacity(strtab_ptr + 4);

    // COFF file header
    out.extend_from_slice(&machine.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    out.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    out.extend_from_slice(&(sym_ptr as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // NumberOfSymbols
    out.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    out.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // Section header ".rsrc"
    out.extend_from_slice(b".rsrc\0\0\0");
    out.extend_from_slice(&(rsrc.len() as u32).to_le_bytes()); // VirtualSize
    out.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    out.extend_from_slice(&(rsrc.len() as u32).to_le_bytes()); // SizeOfRawData
    out.extend_from_slice(&(raw_ptr as u32).to_le_bytes()); // PointerToRawData
    out.extend_from_slice(&(reloc_ptr as u32).to_le_bytes()); // PointerToRelocations
    out.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    out.extend_from_slice(&(relocs.len() as u16).to_le_bytes()); // NumberOfRelocations
    out.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    out.extend_from_slice(&0x4000_0040u32.to_le_bytes()); // INITIALIZED_DATA | MEM_READ

    out.extend_from_slice(&rsrc);

    for r in &relocs {
        out.extend_from_slice(&r.to_le_bytes()); // VirtualAddress
        out.extend_from_slice(&0u32.to_le_bytes()); // SymbolTableIndex (.rsrc)
        out.extend_from_slice(&reloc_type.to_le_bytes());
    }

    // Symbol table entry: section symbol ".rsrc" (value 0, section 1, STATIC)
    out.extend_from_slice(b".rsrc\0\0\0");
    out.extend_from_slice(&0u32.to_le_bytes()); // Value
    out.extend_from_slice(&1i16.to_le_bytes()); // SectionNumber
    out.extend_from_slice(&0u16.to_le_bytes()); // Type
    out.push(3); // StorageClass = IMAGE_SYM_CLASS_STATIC
    out.push(0); // NumberOfAuxSymbols

    // String table (kosong, hanya ukuran)
    out.extend_from_slice(&4u32.to_le_bytes());

    out
}
