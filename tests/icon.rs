//! weavr.exe carries the Weavr icon, so Explorer, the taskbar and shortcuts show it.
#![cfg(all(windows, target_env = "msvc"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn the_exe_carries_every_size_of_the_icon() {
    let exe = std::fs::read(env!("CARGO_BIN_EXE_weavr")).unwrap();
    let ico = include_bytes!("../weavr.ico");
    let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
    assert_eq!(count, 7, "16 to 256 pixels");
    for entry in ico[6..].as_chunks::<16>().0.iter().take(count) {
        let size = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let start = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        assert!(
            contains(&exe, &ico[start..start + size]),
            "the {} pixel picture is missing",
            if entry[0] == 0 {
                256
            } else {
                u32::from(entry[0])
            }
        );
    }
}
