use super::{Frame, Images, Placement, Role, Session, Span, Theme, frame::Block};
use crate::kitty::Preview;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

// Reserve space for the surrounding frame and the JSON envelope. The estimate
// for a cell includes its structured RGB span and its ANSI representation.
pub(super) const ART_BUDGET: usize = 512 * 1024;

impl Session {
    /// Bind at most eight explicitly named PNG files supplied by the host.
    /// An invalid replacement preserves the old binding and its cached image.
    pub fn asset(&mut self, name: &str, png: &[u8]) -> Result<(), String> {
        if self.completion.is_some() {
            return Err("Session is closed".into());
        }
        if !(1..=48).contains(&name.len())
            || !name.as_bytes()[0].is_ascii_alphabetic()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("Use a short ASCII asset ID".into());
        }
        if self.assets.len() >= 8 && !self.assets.contains_key(name) {
            return Err("Bind at most eight assets".into());
        }
        if png.len() > 2 << 20 {
            return Err("PNG exceeds 2 MiB".into());
        }
        let mut reader = ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
        let mut limits = Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(32 << 20);
        reader.limits(limits);
        let decoder = reader
            .into_decoder()
            .map_err(|_| "Invalid or oversized PNG")?;
        let (w, h) = decoder.dimensions();
        if u64::from(w) * u64::from(h) > 4_000_000 || decoder.total_bytes() > 32 << 20 {
            return Err("PNG exceeds four million pixels".into());
        }
        let image = DynamicImage::from_decoder(decoder).map_err(|_| "Invalid PNG")?;
        let image = if w > 384 || h > 192 {
            image.thumbnail(384, 192)
        } else {
            image
        };
        // A fixed, lossless Sub filter avoids testing five encodings per
        // scanline when opening a review. The same frame byte cap applies.
        let preview = Preview::from_image(image, image::codecs::png::FilterType::Sub)
            .map_err(|_| "Could not prepare PNG")?;
        self.assets.insert(name.to_owned(), preview);
        self.view.invalidate();
        Ok(())
    }
}

/// Render only the artwork for a legacy preview. Height is the available
/// artwork area. Keep the existing caption in the host for all three modes.
pub fn preview(image: &Preview, width: usize, height: usize, mode: Images, theme: &Theme) -> Frame {
    let mut budget = ART_BUDGET;
    let mut placement = Placement::description("legacy", "");
    let mut block = art(
        image,
        (width.min(1024), height),
        mode,
        theme,
        &mut placement,
        &mut budget,
    );
    if placement.mode != Images::Text {
        block.images.push(placement);
    }
    block.viewport(theme, 0, height, None)
}

pub(super) fn art(
    image: &Preview,
    (width, height): (usize, usize),
    mode: Images,
    theme: &Theme,
    placement: &mut Placement,
    budget: &mut usize,
) -> Block {
    let mut result = Block::default();
    if width < 12 || height < 2 || mode == Images::Text {
        return result;
    }
    let (cols, rows) = image.fit(width.min(96), height.min(12));
    if cols < 2 {
        return result;
    }
    let cost = match mode {
        Images::Kitty => {
            let len = image.base64().len();
            len + 128 + len.div_ceil(4096) * 24
        }
        Images::Unicode => cols * rows * 180,
        Images::Text => unreachable!(),
    };
    if cost > *budget {
        return result;
    }
    *budget -= cost;
    placement.mode = mode;
    placement.x = (width - cols) / 2;
    placement.width = cols;
    placement.height = rows;
    let mut body = Block::default();
    if mode == Images::Kitty {
        placement.packet = Some(image.placed(cols, rows).into());
        for _ in 0..rows {
            body.line(Span::new(" ".repeat(cols), Role::Image));
        }
    } else {
        let pixels = image.pixels(cols, rows, theme.palette.canvas);
        for pair in pixels.chunks_exact(cols * 2) {
            let mut row = Vec::<Span>::new();
            let (upper, lower) = pair.split_at(cols);
            for (&top, &bottom) in upper.iter().zip(lower) {
                if let Some(last) = row.last_mut()
                    && last.fg == Some(top)
                    && last.bg == Some(bottom)
                {
                    last.text.push('▀');
                } else {
                    let mut span = Span::new("▀", Role::Image);
                    span.fg = Some(top);
                    span.bg = Some(bottom);
                    row.push(span);
                }
            }
            body.rows.push(row);
        }
    }
    result.place(body, placement.x, 0);
    result
}
