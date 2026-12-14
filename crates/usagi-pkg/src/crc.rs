//! The engine's string checksum (`appStrCrc`, `Core/Src/UnMisc.cpp`).

/// `GCRCTable`: the table for the polynomial `CRC32_POLY`, most significant
/// bit first (`UnMisc.cpp`'s `appInit`).
fn table() -> [u32; 256] {
    const POLY: u32 = 0x04c1_1db7;
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = (i as u32) << 24;
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ POLY
            } else {
                c << 1
            };
        }
        *slot = c;
    }
    table
}

/// The checksum of a string as `appStrCrc` takes it in a Unicode build:
/// each UTF-16 unit's low byte, then its high byte. A class's dependencies
/// record it for the class's script text (`UStruct::GetScriptTextCRC`).
pub fn str_crc(text: &str) -> u32 {
    let table = table();
    let mut crc = 0xFFFF_FFFFu32;
    for unit in text.encode_utf16() {
        for byte in [unit & 255, unit >> 8] {
            crc = (crc << 8) ^ table[((crc >> 24) ^ u32::from(byte)) as usize];
        }
    }
    !crc
}
