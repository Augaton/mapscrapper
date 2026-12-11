//! CRC-32 (the zlib one), used by the GMA writer and the BSP pakfile.

pub fn crc32(data: &[u8]) -> u32 {
    crc32fast::hash(data)
}

/// Continues a running CRC: `crc32_update(crc32(a), b) == crc32(a ++ b)`.
pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let mut h = crc32fast::Hasher::new_with_initial(crc);
    h.update(data);
    h.finalize()
}
