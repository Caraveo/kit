//! Image sizes for store-artwork checks, read from PNG and JPEG headers only
//! (no decoding, no dependencies).

use std::io::Read;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub format: Format,
    pub width: u32,
    pub height: u32,
}

/// Read an image's format and size; `None` if it isn't a PNG or JPEG.
pub fn info(path: &Path) -> Option<Info> {
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(512 * 1024).read_to_end(&mut head).ok()?;
    parse(&head)
}

pub fn parse(b: &[u8]) -> Option<Info> {
    if b.len() >= 24 && b.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) && &b[12..16] == b"IHDR" {
        let width = u32::from_be_bytes(b[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(b[20..24].try_into().ok()?);
        return Some(Info { format: Format::Png, width, height });
    }
    if b.len() >= 4 && b[0] == 0xFF && b[1] == 0xD8 {
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = b[i + 1];
            // Start-of-frame markers carry the size (not DHT/JPG/DAC).
            if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                let height = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
                let width = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
                return Some(Info { format: Format::Jpeg, width, height });
            }
            if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                i += 2;
                continue;
            }
            let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
            i += 2 + len;
        }
    }
    None
}

#[cfg(test)]
pub fn png(width: u32, height: u32) -> Vec<u8> {
    let mut b = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    b.extend_from_slice(b"IHDR");
    b.extend_from_slice(&width.to_be_bytes());
    b.extend_from_slice(&height.to_be_bytes());
    b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    b
}

#[cfg(test)]
pub fn jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08];
    b.extend_from_slice(&height.to_be_bytes());
    b.extend_from_slice(&width.to_be_bytes());
    b.extend_from_slice(&[0x03; 12]);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_png_and_jpeg_sizes() {
        assert_eq!(parse(&png(920, 430)), Some(Info { format: Format::Png, width: 920, height: 430 }));
        assert_eq!(parse(&jpeg(1920, 1080)), Some(Info { format: Format::Jpeg, width: 1920, height: 1080 }));
        assert_eq!(parse(b"GIF89a......"), None);
    }
}
