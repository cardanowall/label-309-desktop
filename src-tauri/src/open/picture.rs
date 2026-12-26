//! How large a picture is once it is decoded.
//!
//! The window decodes a picture as a whole, whatever part of it is on the screen, and a
//! small file may hold a very large one of a single color. So the size it says it has is
//! read before it is shown.

use std::io::{self, BufReader, Read, Seek, SeekFrom};

use crate::open::PreviewSource;

/// How many pixels a picture that is shown may have, at four bytes each: half a gigabyte.
/// The photos of cameras and telephones have fewer.
const MAX_PIXELS: u64 = 1 << 27;

/// An icon file has pictures of one icon in several sizes, never this many.
const MAX_ICONS: u16 = 64;

/// Whether the window can take the picture in `source`. `None` when it does not say how
/// large it is, and so is none that could be shown.
pub fn fits(source: &PreviewSource) -> Option<bool> {
    let mut reader = BufReader::new(Reader { source, at: 0 });
    let mut head = [0; 6];
    reader.read_exact(&mut head).ok()?;
    let (width, height) = if head[..4] == [0, 0, 1, 0] {
        largest_icon(&mut reader, u16::from_le_bytes([head[4], head[5]]))?
    } else {
        reader.rewind().ok()?;
        let size = imagesize::reader_size(reader).ok()?;
        (size.width as u64, size.height as u64)
    };
    Some(width.saturating_mul(height) <= MAX_PIXELS)
}

/// The size of the picture of an icon with the most pixels, as the picture itself says: the
/// list of them has room for no more than 256 pixels a side, and a picture is free to have
/// more.
fn largest_icon(reader: &mut BufReader<Reader<'_>>, count: u16) -> Option<(u64, u64)> {
    let mut places = Vec::new();
    for _ in 0..count.min(MAX_ICONS) {
        let mut entry = [0; 16];
        reader.read_exact(&mut entry).ok()?;
        let place: [u8; 4] = entry[12..].try_into().ok()?;
        places.push(u64::from(u32::from_le_bytes(place)));
    }
    let mut sizes = Vec::new();
    for place in places {
        reader.seek(SeekFrom::Start(place)).ok()?;
        let mut head = [0; 24];
        reader.read_exact(&mut head).ok()?;
        let side = |at: usize| <[u8; 4]>::try_from(&head[at..at + 4]).ok();
        let size = if head.starts_with(b"\x89PNG") {
            (
                u32::from_be_bytes(side(16)?).into(),
                u32::from_be_bytes(side(20)?).into(),
            )
        } else {
            (
                u32::from_le_bytes(side(4)?).into(),
                u32::from_le_bytes(side(8)?).into(),
            )
        };
        sizes.push(size);
    }
    let pixels = |(width, height): &(u64, u64)| width.saturating_mul(*height);
    let largest = sizes.into_iter().max_by_key(pixels);
    largest.filter(|_| count <= MAX_ICONS)
}

/// Reads the content of an opened file from any place in it.
struct Reader<'s> {
    source: &'s PreviewSource,
    at: u64,
}

impl Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.source.len().saturating_sub(self.at);
        let wanted = left.min(buf.len() as u64);
        if wanted == 0 {
            return Ok(0);
        }
        let window = self
            .source
            .window(self.at, self.at + wanted - 1)
            .ok_or(io::ErrorKind::Other)?;
        buf[..window.len()].copy_from_slice(&window);
        self.at += window.len() as u64;
        Ok(window.len())
    }
}

impl Seek for Reader<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.source.len().checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroizing;

    fn fits_bytes(bytes: &[u8]) -> Option<bool> {
        fits(&PreviewSource::Buffered(Zeroizing::new(bytes.to_vec())))
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(width.to_be_bytes());
        png.extend(height.to_be_bytes());
        png.extend([8, 6, 0, 0, 0]);
        png
    }

    /// A photo whose size comes after `before` bytes of what the camera says of it.
    fn jpeg(width: u16, height: u16, before: usize) -> Vec<u8> {
        let mut jpeg = vec![0xff, 0xd8];
        for _ in 0..before.div_ceil(60_000) {
            jpeg.extend([0xff, 0xe1]);
            jpeg.extend(60_002_u16.to_be_bytes());
            jpeg.resize(jpeg.len() + 60_000, 0);
        }
        jpeg.extend([0xff, 0xc0, 0, 17, 8]);
        jpeg.extend(height.to_be_bytes());
        jpeg.extend(width.to_be_bytes());
        jpeg.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        jpeg
    }

    fn gif(width: u16, height: u16) -> Vec<u8> {
        let mut gif = b"GIF89a".to_vec();
        gif.extend(width.to_le_bytes());
        gif.extend(height.to_le_bytes());
        gif.extend([0, 0, 0]);
        gif
    }

    /// An icon that lists its pictures as small ones.
    fn icon(pictures: &[Vec<u8>]) -> Vec<u8> {
        let mut icon = vec![0, 0, 1, 0];
        icon.extend(u16::try_from(pictures.len()).unwrap().to_le_bytes());
        let mut place = 6 + 16 * pictures.len();
        for picture in pictures {
            icon.extend([32, 32, 0, 0, 1, 0, 32, 0]);
            icon.extend(u32::try_from(picture.len()).unwrap().to_le_bytes());
            icon.extend(u32::try_from(place).unwrap().to_le_bytes());
            place += picture.len();
        }
        icon.extend(pictures.concat());
        icon
    }

    #[test]
    fn a_picture_is_measured_by_its_pixels_and_not_by_its_file() {
        for (small, large) in [
            (png(4_000, 3_000), png(16_000, 16_000)),
            (jpeg(8_160, 6_120, 200_000), jpeg(60_000, 60_000, 200_000)),
            (gif(600, 400), gif(u16::MAX, u16::MAX)),
            (
                icon(&[png(16, 16), png(256, 256)]),
                icon(&[png(16, 16), png(16_000, 16_000), png(32, 32)]),
            ),
            // The widest is not the one with the most pixels.
            (
                icon(&[png(256, 256), png(16_000, 1)]),
                icon(&[png(12_000, 12_000), png(16_000, 1)]),
            ),
        ] {
            assert_eq!(fits_bytes(&small), Some(true));
            assert_eq!(fits_bytes(&large), Some(false));
        }
        assert_eq!(fits_bytes(&png(u32::MAX, u32::MAX)), Some(false));
    }

    #[test]
    fn what_does_not_say_its_size_is_no_picture() {
        for bytes in [
            &b""[..],
            &png(10, 10)[..12],
            b"\xff\xd8\xff\xe0",
            &icon(&[]),
        ] {
            assert_eq!(fits_bytes(bytes), None);
        }
    }
}
