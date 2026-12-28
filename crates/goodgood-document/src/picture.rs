//! PNG sizes and pixels shared by the document encoders and the printer page
//! list.

use std::io::Cursor;

/// The width and height from the PNG header.
pub(crate) fn size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24
        || png[..8] != [0x89, b'P', b'N', b'G', 13, 10, 26, 10]
        || &png[12..16] != b"IHDR"
    {
        return None;
    }
    let width = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(png[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

/// A PNG decoded to eight-bit RGB, with transparent pixels put on white.
pub(crate) struct Decoded {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

pub(crate) fn decode(png: &[u8]) -> Option<Decoded> {
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buffer).ok()?;
    if frame.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let pixels = &buffer[..frame.buffer_size()];
    let rgb = match frame.color_type {
        png::ColorType::Rgb => pixels.to_vec(),
        png::ColorType::Rgba => flatten_rgba(pixels),
        png::ColorType::Grayscale => pixels
            .iter()
            .flat_map(|value| [*value, *value, *value])
            .collect(),
        png::ColorType::GrayscaleAlpha => {
            let flattened = flatten_gray_alpha(pixels);
            flattened
                .into_iter()
                .flat_map(|value| [value, value, value])
                .collect()
        }
        png::ColorType::Indexed => return None,
    };
    if rgb.len() != frame.width as usize * frame.height as usize * 3 {
        return None;
    }
    Some(Decoded {
        width: frame.width,
        height: frame.height,
        rgb,
    })
}

fn blend(color: u8, alpha: u8) -> u8 {
    ((u32::from(color) * u32::from(alpha) + 255 * (255 - u32::from(alpha))) / 255) as u8
}

fn flatten_rgba(pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() / 4 * 3);
    for pixel in pixels.as_chunks::<4>().0 {
        let alpha = pixel[3];
        out.extend([
            blend(pixel[0], alpha),
            blend(pixel[1], alpha),
            blend(pixel[2], alpha),
        ]);
    }
    out
}

fn flatten_gray_alpha(pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() / 2);
    for pixel in pixels.as_chunks::<2>().0 {
        out.push(blend(pixel[0], pixel[1]));
    }
    out
}
