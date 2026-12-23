//! Puts weavr.ico into weavr.exe. A Windows resource file is a plain list of records, so it is
//! written here and handed to the linker: no resource compiler and no extra crate, which also
//! makes it work when the release is cross-compiled on Linux.

use std::error::Error;
use std::path::Path;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=weavr.ico");
    // The target, not the machine this runs on.
    if std::env::var("CARGO_CFG_TARGET_OS")? != "windows"
        || std::env::var("CARGO_CFG_TARGET_ENV")? != "msvc"
    {
        return Ok(());
    }
    let out = Path::new(&std::env::var("OUT_DIR")?).join("weavr.res");
    std::fs::write(&out, resources(&std::fs::read("weavr.ico")?)?)?;
    println!("cargo:rustc-link-arg-bins={}", out.display());
    Ok(())
}

/// Turns an .ico file into a .res file: one RT_ICON per picture, then the group that lists them.
fn resources(ico: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let count = u16::from_le_bytes(ico.get(4..6).ok_or("weavr.ico is cut short")?.try_into()?);
    // Every .res file starts with an empty record.
    let mut res = Vec::new();
    record(&mut res, 0, 0, 0, &[])?;
    let mut group = ico.get(..6).ok_or("weavr.ico is cut short")?.to_vec();
    for id in 1..=count {
        let at = 6 + 16 * (usize::from(id) - 1);
        let entry = ico.get(at..at + 16).ok_or("weavr.ico is cut short")?;
        let size = u32::from_le_bytes(entry[8..12].try_into()?) as usize;
        let start = u32::from_le_bytes(entry[12..16].try_into()?) as usize;
        let picture = ico
            .get(start..start + size)
            .ok_or("weavr.ico is cut short")?;
        record(&mut res, RT_ICON, id, 0x1010, picture)?;
        // The same entry as in the file, with the picture's id in place of its offset.
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&id.to_le_bytes());
    }
    record(&mut res, RT_GROUP_ICON, 1, 0x1030, &group)?;
    Ok(res)
}

/// One RESOURCEHEADER with a numeric type and name, then the data padded to four bytes.
fn record(
    res: &mut Vec<u8>,
    kind: u16,
    id: u16,
    flags: u16,
    data: &[u8],
) -> Result<(), Box<dyn Error>> {
    res.extend_from_slice(&u32::try_from(data.len())?.to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes());
    for number in [kind, id] {
        res.extend_from_slice(&0xffffu16.to_le_bytes());
        res.extend_from_slice(&number.to_le_bytes());
    }
    res.extend_from_slice(&0u32.to_le_bytes()); // data version
    res.extend_from_slice(&flags.to_le_bytes());
    let language: u16 = if kind == 0 { 0 } else { 0x0409 };
    res.extend_from_slice(&language.to_le_bytes());
    res.extend_from_slice(&[0; 8]); // version, characteristics
    res.extend_from_slice(data);
    res.resize(res.len().next_multiple_of(4), 0);
    Ok(())
}
