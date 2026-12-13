//! Image document (used on every platform): decoding, edit operations and saving.

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage, imageops};
use std::path::{Path, PathBuf};

/// GIF is left out on purpose: libmpv plays it, so animations work.
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "jfif", "bmp", "webp", "tif", "tiff", "ico",
];

/// (menu label, w/h ratio). 0.0 = free, negative = the image's own ratio.
pub const RATIOS: &[(&str, f64)] = &[
    ("Free", 0.0),
    ("Original", -1.0),
    ("1:1", 1.0),
    ("4:3", 4.0 / 3.0),
    ("3:4", 3.0 / 4.0),
    ("16:9", 16.0 / 9.0),
    ("9:16", 9.0 / 16.0),
];

pub fn is_image_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| IMAGE_EXTENSIONS.contains(&s.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Rectangle in image pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PxRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// w/h ratio for choice `index` in [`RATIOS`]; `None` = free.
pub fn ratio_value(index: usize, size: (u32, u32)) -> Option<f64> {
    let r = RATIOS[index].1;
    if r == 0.0 {
        None
    } else if r < 0.0 {
        Some(size.0 as f64 / size.1 as f64)
    } else {
        Some(r)
    }
}

/// Largest centered selection with the given ratio.
pub fn centered_crop(size: (u32, u32), ratio: f64) -> PxRect {
    let (iw, ih) = size;
    let (mut w, mut h) = (iw as f64, iw as f64 / ratio);
    if h > ih as f64 {
        h = ih as f64;
        w = h * ratio;
    }
    let (w, h) = ((w.round() as u32).clamp(1, iw), (h.round() as u32).clamp(1, ih));
    PxRect { x: (iw - w) / 2, y: (ih - h) / 2, w, h }
}

/// Selection from the anchor point to the cursor, clamped to the image.
pub fn selection_rect(
    anchor: (f64, f64),
    cur: (f64, f64),
    size: (u32, u32),
    ratio: Option<f64>,
) -> Option<PxRect> {
    let (iw, ih) = (size.0 as f64, size.1 as f64);
    let ax = anchor.0.clamp(0.0, iw);
    let ay = anchor.1.clamp(0.0, ih);
    let left = cur.0 < ax;
    let up = cur.1 < ay;
    let max_w = if left { ax } else { iw - ax };
    let max_h = if up { ay } else { ih - ay };
    let mut w = (cur.0 - ax).abs().min(max_w);
    let mut h = (cur.1 - ay).abs().min(max_h);
    if let Some(r) = ratio {
        w = w.max(h * r).min(max_w).min(max_h * r);
        h = w / r;
    }
    let x = (if left { ax - w } else { ax }).round() as u32;
    let y = (if up { ay - h } else { ay }).round() as u32;
    let w = (w.round() as u32).min(size.0.saturating_sub(x));
    let h = (h.round() as u32).min(size.1.saturating_sub(y));
    (w >= 2 && h >= 2).then_some(PxRect { x, y, w, h })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Crop(PxRect),
    RotateCw,
    RotateCcw,
    FlipH,
    FlipV,
    Grayscale,
    Half,
}

fn apply(img: &RgbaImage, op: Op) -> RgbaImage {
    match op {
        Op::Crop(r) => imageops::crop_imm(img, r.x, r.y, r.w, r.h).to_image(),
        Op::RotateCw => imageops::rotate90(img),
        Op::RotateCcw => imageops::rotate270(img),
        Op::FlipH => imageops::flip_horizontal(img),
        Op::FlipV => imageops::flip_vertical(img),
        Op::Grayscale => {
            let mut out = img.clone();
            for p in out.pixels_mut() {
                let [r, g, b, a] = p.0;
                let y = ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000) as u8;
                p.0 = [y, y, y, a];
            }
            out
        }
        Op::Half => imageops::resize(
            img,
            (img.width() / 2).max(1),
            (img.height() / 2).max(1),
            imageops::FilterType::Lanczos3,
        ),
    }
}

pub struct ImageDoc {
    pub path: PathBuf,
    pub file_size: u64,
    original: RgbaImage,
    current: RgbaImage,
    ops: Vec<Op>,
    saved_ops: Vec<Op>,
}

impl ImageDoc {
    pub fn load(path: &Path) -> Result<Self, String> {
        let err = |e: &dyn std::fmt::Display| format!("Couldn't open the image: {}", e);
        let mut decoder = ImageReader::open(path)
            .map_err(|e| err(&e))?
            .with_guessed_format()
            .map_err(|e| err(&e))?
            .into_decoder()
            .map_err(|e| err(&e))?;
        // Phone photos store the camera orientation in EXIF
        let orientation = decoder.orientation().ok();
        let mut img = DynamicImage::from_decoder(decoder).map_err(|e| err(&e))?;
        if let Some(o) = orientation {
            img.apply_orientation(o);
        }
        let original = img.into_rgba8();
        Ok(Self {
            path: path.to_path_buf(),
            file_size: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
            current: original.clone(),
            original,
            ops: Vec::new(),
            saved_ops: Vec::new(),
        })
    }

    pub fn pixels(&self) -> &RgbaImage {
        &self.current
    }

    pub fn size(&self) -> (u32, u32) {
        self.current.dimensions()
    }

    pub fn is_dirty(&self) -> bool {
        self.ops != self.saved_ops
    }

    pub fn can_undo(&self) -> bool {
        !self.ops.is_empty()
    }

    pub fn push(&mut self, op: Op) {
        self.current = apply(&self.current, op);
        self.ops.push(op);
    }

    /// Only the list of operations is kept; the image is recomputed from the original (saves memory).
    pub fn undo(&mut self) -> bool {
        if self.ops.pop().is_none() {
            return false;
        }
        self.current = self
            .ops
            .iter()
            .fold(self.original.clone(), |img, &op| apply(&img, op));
        true
    }

    /// Suggested file name: `<name>_edit.<original format>`.
    pub fn suggested_name(&self) -> (String, &'static str) {
        let stem = self
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "image".into());
        let src = self.path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let ext = match src.as_str() {
            "jpg" | "jpeg" | "jfif" => "jpg",
            "webp" => "webp",
            "bmp" => "bmp",
            _ => "png",
        };
        (format!("{}_edit.{}", stem, ext), ext)
    }

    pub fn save(&mut self, out: &Path) -> Result<(), String> {
        let format = ImageFormat::from_path(out)
            .map_err(|_| "Unsupported format (use .png/.jpg/.webp/.bmp)".to_string())?;
        // Write to a temporary file first so a failure can't damage the existing file
        let mut tmp = out.as_os_str().to_owned();
        tmp.push(".hitam-tmp");
        let tmp = PathBuf::from(tmp);
        let result = match format {
            ImageFormat::Jpeg => write_jpeg(&self.current, &tmp),
            _ => self
                .current
                .save_with_format(&tmp, format)
                .map_err(|e| e.to_string()),
        };
        let result = result.and_then(|()| std::fs::rename(&tmp, out).map_err(|e| e.to_string()));
        if let Err(e) = result {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        self.saved_ops = self.ops.clone();
        Ok(())
    }
}

/// JPEG has no transparency: transparent areas are composited onto white.
fn write_jpeg(img: &RgbaImage, path: &Path) -> Result<(), String> {
    let rgb = image::RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let [r, g, b, a] = img.get_pixel(x, y).0;
        let mix = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
        image::Rgb([mix(r), mix(g), mix(b)])
    });
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut w = std::io::BufWriter::new(file);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, 95)
        .encode_image(&rgb)
        .map_err(|e| e.to_string())?;
    std::io::Write::flush(&mut w).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("hitam_test_{}_{}", std::process::id(), name))
    }

    #[test]
    fn crop_rotate_undo_and_save_roundtrip() {
        let src = temp("src.png");
        RgbaImage::from_fn(40, 20, |x, _| image::Rgba([x as u8, 0, 0, 255]))
            .save(&src)
            .unwrap();
        let mut doc = ImageDoc::load(&src).unwrap();
        doc.push(Op::Crop(PxRect { x: 10, y: 5, w: 20, h: 10 }));
        doc.push(Op::RotateCw);
        assert_eq!(doc.size(), (10, 20));
        assert!(doc.is_dirty());

        for ext in ["png", "jpg", "webp", "bmp"] {
            let out = temp(&format!("out.{ext}"));
            doc.save(&out).unwrap();
            assert_eq!(ImageDoc::load(&out).unwrap().size(), (10, 20), "{ext}");
            let _ = std::fs::remove_file(out);
        }
        assert!(!doc.is_dirty());

        assert!(doc.undo());
        assert_eq!(doc.size(), (20, 10));
        assert_eq!(doc.pixels().get_pixel(0, 0).0[0], 10);
        assert!(doc.is_dirty());
        let _ = std::fs::remove_file(src);
    }

    #[test]
    fn selection_stays_inside_image_and_keeps_ratio() {
        let r = selection_rect((90.0, 90.0), (500.0, 500.0), (100, 100), None).unwrap();
        assert_eq!(r, PxRect { x: 90, y: 90, w: 10, h: 10 });
        let r = selection_rect((50.0, 50.0), (-20.0, 40.0), (100, 100), Some(1.0)).unwrap();
        assert_eq!(r, PxRect { x: 0, y: 0, w: 50, h: 50 });
        assert!(selection_rect((10.0, 10.0), (10.5, 10.5), (100, 100), None).is_none());
        assert_eq!(centered_crop((200, 100), 1.0), PxRect { x: 50, y: 0, w: 100, h: 100 });
    }
}
