//! Live Turkish localization pack loader for DirectStorage (`VTRK` v1).
//!
//! Keeps original `.rpf` archives completely untouched on disk:
//! - In `English` mode, renames only the `Polish` option in `Settings -> Language`
//!   to `Türkçe` so the player can select `Türkçe` directly from the game's menu.
//! - When `Türkçe` (`Polish` slot) is selected in `Settings -> Language`, replaces
//!   decompressed `0DRPz` language chunks in memory from `overrides.pack`.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::os::windows::fs::FileExt;
use std::path::PathBuf;
use std::sync::OnceLock;

const MAGIC: &[u8; 8] = b"VTRK\x01\x00\x00\x00";
const ENTRY_BYTES: usize = 24;

struct Pack {
    file: File,
    lengths: HashSet<u32>,
    /// Keyed by `(orig_len, head_crc32)` -> list of `(full_crc32, data_offset)`.
    index: HashMap<(u32, u32), Vec<(u32, u64)>>,
}

static PACK: OnceLock<Option<Pack>> = OnceLock::new();

/// Standard IEEE 802.3 CRC-32 (`zlib.crc32`).
fn crc32(bytes: &[u8]) -> u32 {
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        std::array::from_fn(|i| {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            c
        })
    });
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in bytes {
        crc = table[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

fn pack_path() -> Option<PathBuf> {
    if std::env::var_os("VICTORY_TURKISH").is_some_and(|v| v == "0") {
        return None;
    }
    if let Some(p) = std::env::var_os("VICTORY_TURKISH_PACK").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(local).join("victory").join("turkish-pack").join("overrides.pack"))
}

fn load_pack() -> Option<Pack> {
    let path = pack_path()?;
    let file = File::open(&path).ok()?;
    let mut header = [0u8; 16];
    if file.seek_read(&mut header, 0).ok()? != 16 || &header[..8] != MAGIC {
        tracing::warn!(path = %path.display(), "turkish pack: invalid header");
        return None;
    }
    let count = u32::from_le_bytes(header[8..12].try_into().ok()?) as usize;
    let table_len = count.checked_mul(ENTRY_BYTES)?;
    let mut raw = vec![0u8; table_len];
    let mut read = 0usize;
    while read < table_len {
        let n = file.seek_read(&mut raw[read..], (16 + read) as u64).ok()?;
        if n == 0 {
            return None;
        }
        read += n;
    }
    let mut lengths = HashSet::with_capacity(count);
    let mut index: HashMap<(u32, u32), Vec<(u32, u64)>> = HashMap::with_capacity(count);
    for chunk in raw.chunks_exact(ENTRY_BYTES) {
        let orig_len = u32::from_le_bytes(chunk[0..4].try_into().ok()?);
        let head_crc = u32::from_le_bytes(chunk[4..8].try_into().ok()?);
        let full_crc = u32::from_le_bytes(chunk[8..12].try_into().ok()?);
        let offset = u64::from_le_bytes(chunk[12..20].try_into().ok()?);
        lengths.insert(orig_len);
        index.entry((orig_len, head_crc)).or_default().push((full_crc, offset));
    }
    tracing::info!(
        path = %path.display(),
        chunks = count,
        "Turkish language pack ready (Settings -> Language -> Türkçe)"
    );
    Some(Pack { file, lengths, index })
}

/// Replaces `buf` in place if it matches a localization chunk in `overrides.pack`.
pub(crate) fn apply(buf: &mut [u8]) {
    let Some(pack) = PACK.get_or_init(load_pack).as_ref() else {
        return;
    };
    let Ok(len) = u32::try_from(buf.len()) else {
        return;
    };
    if !pack.lengths.contains(&len) {
        return;
    }
    let head_crc = crc32(&buf[..buf.len().min(4096)]);
    let Some(candidates) = pack.index.get(&(len, head_crc)) else {
        return;
    };
    let full_crc = if buf.len() <= 4096 { head_crc } else { crc32(buf) };
    let Some(&(_, mut offset)) = candidates.iter().find(|&&(c, _)| c == full_crc) else {
        return;
    };
    let mut filled = 0usize;
    let mut scratch = vec![0u8; buf.len()];
    while filled < scratch.len() {
        match pack.file.seek_read(&mut scratch[filled..], offset) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                filled += n;
                offset += n as u64;
            }
        }
    }
    buf.copy_from_slice(&scratch);
}

#[cfg(test)]
mod tests {
    use super::crc32;

    #[test]
    fn ieee_crc32_matches_standard_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }
}
