//! Turning the launcher's pictures into Slint images: the embedded campaign covers (PNG)
//! and save-game thumbnails (palette-indexed pixels from SAVE.DAT). Decoded once and cached
//! by the caller, so a refresh hands Slint the same image and nothing is redrawn needlessly.

use slint::{Color, Image, Rgb8Pixel, SharedPixelBuffer};

use crate::backend::paths::{PREVIEW_H, PREVIEW_PIXELS, PREVIEW_W};

/// Decode embedded PNG bytes, or an empty image if they're somehow not a valid PNG.
pub fn from_png(bytes: &[u8]) -> Image {
    let Ok(decoded) = image::load_from_memory_with_format(bytes, image::ImageFormat::Png) else {
        return Image::default();
    };
    let rgba = decoded.to_rgba8();
    let buffer = SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height());
    Image::from_rgba8(buffer)
}

/// A save's thumbnail: `PREVIEW_W` x `PREVIEW_H` palette indexes, colored with the game's
/// master palette. `None` if the thumbnail is short.
pub fn from_thumbnail(indexes: &[u8], palette: &[(u8, u8, u8)]) -> Option<Image> {
    let indexes = indexes.get(..PREVIEW_PIXELS)?;
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(u32::from(PREVIEW_W), u32::from(PREVIEW_H));
    for (pixel, &index) in buffer.make_mut_slice().iter_mut().zip(indexes) {
        let (r, g, b) = palette.get(usize::from(index)).copied().unwrap_or((0, 0, 0));
        *pixel = Rgb8Pixel { r, g, b };
    }
    Some(Image::from_rgb8(buffer))
}

/// Parse a campaign's `"#rrggbb"` accent, falling back to Pip-Boy green if it's malformed.
pub fn color_from_hex(hex: &str) -> Color {
    let h = hex.trim_start_matches('#');
    let byte = |i: usize| h.get(i..i + 2).and_then(|s| u8::from_str_radix(s, 16).ok());
    match (h.len(), byte(0), byte(2), byte(4)) {
        (6, Some(r), Some(g), Some(b)) => Color::from_rgb_u8(r, g, b),
        _ => Color::from_rgb_u8(0x5d, 0xfc, 0x8a),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_accents_and_falls_back_on_bad_input() {
        assert_eq!(color_from_hex("#5d9dfc"), Color::from_rgb_u8(0x5d, 0x9d, 0xfc));
        assert_eq!(color_from_hex("nope"), Color::from_rgb_u8(0x5d, 0xfc, 0x8a));
    }

    #[test]
    fn every_campaign_cover_decodes() {
        for campaign in crate::backend::campaigns::CAMPAIGNS {
            let image = from_png(campaign.cover);
            assert!(image.size().width > 0, "{} cover didn't decode", campaign.id);
        }
    }

    #[test]
    fn thumbnail_needs_a_full_preview() {
        let palette = vec![(1, 2, 3); 256];
        assert!(from_thumbnail(&[0; 10], &palette).is_none());
        let image = from_thumbnail(&vec![0; PREVIEW_PIXELS], &palette).unwrap();
        assert_eq!(image.size().width, u32::from(PREVIEW_W));
    }
}
