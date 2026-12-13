//! Mode gambar (Windows): tampilan zoom/geser, crop interaktif, dan toolbar edit.

use super::*;
use crate::image_doc::{ImageDoc, Op, PxRect, RATIOS, centered_crop, ratio_value, selection_rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImgBtn {
    Prev,
    Next,
    Crop,
    Ratio,
    Apply,
    Cancel,
    RotateL,
    RotateR,
    FlipH,
    FlipV,
    Gray,
    Half,
    Undo,
    Fit,
    Actual,
    Save,
}

#[derive(Debug, Clone, Copy)]
enum ImgDrag {
    None,
    Pan { last: (i32, i32) },
    /// Gambar seleksi dari titik jangkar (piksel gambar)
    Select { anchor: (f64, f64) },
    Move { grab: (f64, f64) },
}

pub(super) struct ImageView {
    pub doc: ImageDoc,
    /// None = pas ke jendela
    zoom: Option<f64>,
    /// Titik gambar yang berada di tengah kanvas
    center: (f64, f64),
    crop_mode: bool,
    crop: Option<PxRect>,
    ratio: usize,
    drag: ImgDrag,
    /// Salinan BGRA untuk GDI
    bgra: Vec<u8>,
    revision: u64,
    cache: std::cell::RefCell<Option<CanvasCache>>,
}

struct CanvasCache {
    bmp: HBITMAP,
    key: (u64, i32, i32, u64, u64, u64, bool),
}

impl Drop for CanvasCache {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.bmp);
        }
    }
}

impl ImageView {
    fn new(doc: ImageDoc) -> Self {
        let mut v = Self {
            doc,
            zoom: None,
            center: (0.0, 0.0),
            crop_mode: false,
            crop: None,
            ratio: 0,
            drag: ImgDrag::None,
            bgra: Vec::new(),
            revision: 0,
            cache: Default::default(),
        };
        v.refresh();
        v
    }

    /// Dipanggil setiap piksel berubah. Area transparan diberi kotak-kotak.
    fn refresh(&mut self) {
        let img = self.doc.pixels();
        let w = img.width() as usize;
        self.bgra.clear();
        self.bgra.reserve(img.as_raw().len());
        for (i, p) in img.as_raw().chunks_exact(4).enumerate() {
            let a = p[3] as u32;
            if a == 255 {
                self.bgra.extend_from_slice(&[p[2], p[1], p[0], 255]);
            } else {
                let bg = if ((i % w) / 8 + (i / w) / 8) % 2 == 0 { 90 } else { 120 };
                let mix = |c: u8| ((c as u32 * a + bg * (255 - a)) / 255) as u8;
                self.bgra.extend_from_slice(&[mix(p[2]), mix(p[1]), mix(p[0]), 255]);
            }
        }
        self.recenter();
        self.crop = None;
        self.revision += 1;
    }

    fn recenter(&mut self) {
        let (iw, ih) = self.doc.size();
        self.center = (iw as f64 / 2.0, ih as f64 / 2.0);
        self.zoom = None;
    }

    fn fit_scale(&self, canvas: IRect) -> f64 {
        let (iw, ih) = self.doc.size();
        let pad = 16;
        ((canvas.w - pad).max(1) as f64 / iw as f64)
            .min((canvas.h - pad).max(1) as f64 / ih as f64)
            .min(1.0)
    }

    fn scale(&self, canvas: IRect) -> f64 {
        self.zoom.unwrap_or_else(|| self.fit_scale(canvas))
    }

    fn to_screen(&self, canvas: IRect, ix: f64, iy: f64) -> (i32, i32) {
        let s = self.scale(canvas);
        (
            (canvas.x as f64 + canvas.w as f64 / 2.0 + (ix - self.center.0) * s).round() as i32,
            (canvas.y as f64 + canvas.h as f64 / 2.0 + (iy - self.center.1) * s).round() as i32,
        )
    }

    fn to_image(&self, canvas: IRect, x: i32, y: i32) -> (f64, f64) {
        let s = self.scale(canvas);
        (
            (x as f64 - canvas.x as f64 - canvas.w as f64 / 2.0) / s + self.center.0,
            (y as f64 - canvas.y as f64 - canvas.h as f64 / 2.0) / s + self.center.1,
        )
    }

    fn crop_screen_rect(&self, canvas: IRect) -> Option<IRect> {
        let c = self.crop?;
        let (x0, y0) = self.to_screen(canvas, c.x as f64, c.y as f64);
        let (x1, y1) = self.to_screen(canvas, (c.x + c.w) as f64, (c.y + c.h) as f64);
        Some(IRect::new(x0, y0, x1 - x0, y1 - y0))
    }

    fn default_crop(&self) -> Option<PxRect> {
        ratio_value(self.ratio, self.doc.size()).map(|r| centered_crop(self.doc.size(), r))
    }
}

impl App {
    pub(super) fn open_image(&mut self, path: PathBuf) {
        match ImageDoc::load(&path) {
            Ok(doc) => {
                if let Some(p) = self.player.as_mut() {
                    p.stop();
                }
                self.show_trim = false;
                self.image = Some(ImageView::new(doc));
            }
            Err(e) => {
                // MessageBox, karena toast tertutup jendela video bila sedang memutar
                let wt = to_wide(&e);
                let wc = to_wide("Hitam");
                unsafe {
                    MessageBoxW(self.hwnd, wt.as_ptr(), wc.as_ptr(), MB_OK | MB_ICONWARNING);
                }
                return;
            }
        }
        self.recompute_layout();
        self.update_video_hwnd_bounds();
        self.sync_window_title();
        self.sync_timer();
        self.invalidate_all();
    }

    /// false = pengguna batal; jangan tinggalkan gambar yang sedang diedit.
    pub(super) fn confirm_discard_image(&mut self) -> bool {
        if !self.image.as_ref().is_some_and(|v| v.doc.is_dirty()) {
            return true;
        }
        let wt = to_wide("Perubahan gambar belum disimpan. Buang perubahan?");
        let wc = to_wide("Hitam");
        unsafe {
            MessageBoxW(
                self.hwnd,
                wt.as_ptr(),
                wc.as_ptr(),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            ) == IDYES
        }
    }

    pub(super) fn is_cropping(&self) -> bool {
        self.image.as_ref().is_some_and(|v| v.crop_mode)
    }

    pub(super) fn save_image(&mut self) {
        let Some(v) = self.image.as_ref() else {
            return;
        };
        let src = v.doc.path.clone();
        let (name, ext) = v.doc.suggested_name();
        // Filter pertama = format asal
        let mut filters = [("PNG", "png"), ("JPEG", "jpg"), ("WebP (lossless)", "webp"), ("Bitmap", "bmp")];
        filters.sort_by_key(|f| f.1 != ext);
        let mut dialog = rfd::FileDialog::new()
            .set_title("Simpan Gambar")
            .set_file_name(name);
        for (label, e) in filters {
            dialog = dialog.add_filter(label, &[e]);
        }
        if let Some(dir) = src.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(out) = dialog.save_file() else {
            return;
        };
        let Some(v) = self.image.as_mut() else {
            return;
        };
        match v.doc.save(&out) {
            Ok(()) => {
                if !self.playlist.contains(&out) && out.parent() == src.parent() {
                    self.playlist.push(out);
                }
                self.show_toast("Gambar disimpan");
            }
            Err(e) => self.show_toast(format!("Gagal simpan: {}", e)),
        }
        self.recompute_layout();
        self.sync_window_title();
        self.invalidate_all();
    }

    fn image_changed(&mut self) {
        if let Some(v) = self.image.as_mut() {
            v.refresh();
        }
        self.recompute_layout();
        self.sync_window_title();
        self.invalidate_all();
    }

    fn image_op(&mut self, op: Op) {
        let Some(v) = self.image.as_mut() else {
            return;
        };
        v.doc.push(op);
        v.crop_mode = false;
        self.image_changed();
    }

    pub(super) fn image_action(&mut self, btn: ImgBtn) {
        match btn {
            ImgBtn::Prev => return self.play_prev(),
            ImgBtn::Next => return self.play_next(),
            ImgBtn::RotateL => return self.image_op(Op::RotateCcw),
            ImgBtn::RotateR => return self.image_op(Op::RotateCw),
            ImgBtn::FlipH => return self.image_op(Op::FlipH),
            ImgBtn::FlipV => return self.image_op(Op::FlipV),
            ImgBtn::Gray => return self.image_op(Op::Grayscale),
            ImgBtn::Half => return self.image_op(Op::Half),
            ImgBtn::Save => return self.save_image(),
            ImgBtn::Undo => {
                if self.image.as_mut().is_some_and(|v| v.doc.undo()) {
                    self.image_changed();
                }
                return;
            }
            ImgBtn::Apply => {
                match self.image.as_ref().and_then(|v| v.crop) {
                    Some(r) => self.image_op(Op::Crop(r)),
                    None => self.show_toast("Tarik dulu area yang mau dipotong"),
                }
                return;
            }
            ImgBtn::Ratio => {
                let cur = self.image.as_ref().map_or(0, |v| v.ratio);
                let items: Vec<(u32, &str, bool, bool)> = RATIOS
                    .iter()
                    .enumerate()
                    .map(|(i, r)| (i as u32 + 1, r.0, true, i == cur))
                    .collect();
                let cmd = self.show_popup_menu(HitId::Image(ImgBtn::Ratio), &items) as usize;
                if let Some(v) = self.image.as_mut() {
                    if cmd >= 1 && cmd <= RATIOS.len() {
                        v.ratio = cmd - 1;
                        v.crop = v.default_crop();
                    }
                }
            }
            ImgBtn::Crop | ImgBtn::Cancel => {
                if let Some(v) = self.image.as_mut() {
                    v.crop_mode = btn == ImgBtn::Crop && !v.crop_mode;
                    v.crop = if v.crop_mode { v.default_crop() } else { None };
                    v.recenter();
                }
            }
            ImgBtn::Fit | ImgBtn::Actual => {
                if let Some(v) = self.image.as_mut() {
                    v.recenter();
                    v.zoom = (btn == ImgBtn::Actual).then_some(1.0);
                }
            }
        }
        self.recompute_layout();
        self.invalidate_all();
    }

    /// Kembalikan true bila tombol sudah ditangani mode gambar.
    pub(super) fn image_key(&mut self, vk: u16, ctrl: bool, shift: bool) -> bool {
        let Some(v) = self.image.as_ref() else {
            return false;
        };
        let cropping = v.crop_mode;
        let btn = if ctrl {
            match vk {
                0x53 => ImgBtn::Save, // Ctrl+S
                0x5A => ImgBtn::Undo, // Ctrl+Z
                _ => return false,
            }
        } else {
            match vk {
                VK_LEFT | VK_PRIOR => ImgBtn::Prev,
                VK_RIGHT | VK_NEXT | VK_SPACE => ImgBtn::Next,
                VK_RETURN if cropping => ImgBtn::Apply,
                VK_ESCAPE if cropping => ImgBtn::Cancel,
                0x43 => ImgBtn::Crop, // C
                0x52 if shift => ImgBtn::RotateL,
                0x52 => ImgBtn::RotateR, // R
                0x48 => ImgBtn::FlipH,   // H
                0x56 => ImgBtn::FlipV,   // V
                0x30 | VK_NUMPAD0 => ImgBtn::Fit,
                0x31 | VK_NUMPAD1 => ImgBtn::Actual,
                // Tombol umum jendela tetap diteruskan (F, F11, Esc, P, Tab)
                0x46 | VK_F11 | VK_ESCAPE | 0x50 | VK_TAB => return false,
                // Sisanya tombol khusus video: abaikan
                _ => return true,
            }
        };
        self.image_action(btn);
        true
    }

    pub(super) fn image_mouse_down(&mut self, x: i32, y: i32) {
        let canvas = self.layout.video_rect;
        let Some(v) = self.image.as_mut() else {
            return;
        };
        let p = v.to_image(canvas, x, y);
        v.drag = if !v.crop_mode {
            ImgDrag::Pan { last: (x, y) }
        } else if let (Some(c), Some(sr)) = (v.crop, v.crop_screen_rect(canvas)) {
            // Sudut = ubah ukuran, bagian dalam = geser, di luar = seleksi baru
            let near = |px: i32, py: i32| (x - px).abs() <= 10 && (y - py).abs() <= 10;
            let (l, t) = (c.x as f64, c.y as f64);
            let (r, b) = (l + c.w as f64, t + c.h as f64);
            if near(sr.x, sr.y) {
                ImgDrag::Select { anchor: (r, b) }
            } else if near(sr.right(), sr.y) {
                ImgDrag::Select { anchor: (l, b) }
            } else if near(sr.x, sr.bottom()) {
                ImgDrag::Select { anchor: (r, t) }
            } else if near(sr.right(), sr.bottom()) {
                ImgDrag::Select { anchor: (l, t) }
            } else if sr.contains(x, y) {
                ImgDrag::Move { grab: (p.0 - l, p.1 - t) }
            } else {
                v.crop = None;
                ImgDrag::Select { anchor: p }
            }
        } else {
            ImgDrag::Select { anchor: p }
        };
        unsafe {
            SetCapture(self.hwnd);
        }
    }

    /// true bila sedang menyeret di kanvas gambar.
    pub(super) fn image_mouse_move(&mut self, x: i32, y: i32) -> bool {
        let canvas = self.layout.video_rect;
        let Some(v) = self.image.as_mut() else {
            return false;
        };
        match v.drag {
            ImgDrag::None => return false,
            ImgDrag::Pan { last } => {
                let s = v.scale(canvas);
                let (w, h) = v.doc.size();
                // Hanya bisa digeser bila gambar lebih besar dari kanvas
                if w as f64 * s > canvas.w as f64 {
                    v.center.0 = (v.center.0 - (x - last.0) as f64 / s).clamp(0.0, w as f64);
                }
                if h as f64 * s > canvas.h as f64 {
                    v.center.1 = (v.center.1 - (y - last.1) as f64 / s).clamp(0.0, h as f64);
                }
                v.drag = ImgDrag::Pan { last: (x, y) };
            }
            ImgDrag::Select { anchor } => {
                let cur = v.to_image(canvas, x, y);
                let ratio = ratio_value(v.ratio, v.doc.size());
                v.crop = selection_rect(anchor, cur, v.doc.size(), ratio);
            }
            ImgDrag::Move { grab } => {
                let cur = v.to_image(canvas, x, y);
                let (w, h) = v.doc.size();
                if let Some(c) = v.crop.as_mut() {
                    c.x = (cur.0 - grab.0).round().clamp(0.0, (w - c.w) as f64) as u32;
                    c.y = (cur.1 - grab.1).round().clamp(0.0, (h - c.h) as f64) as u32;
                }
            }
        }
        self.invalidate_rect(canvas);
        self.invalidate_rect(self.layout.top_bar);
        true
    }

    pub(super) fn image_mouse_up(&mut self) {
        let canvas = self.layout.video_rect;
        if let Some(v) = self.image.as_mut() {
            if !matches!(v.drag, ImgDrag::None) {
                v.drag = ImgDrag::None;
                unsafe {
                    ReleaseCapture();
                }
                self.invalidate_rect(canvas);
            }
        }
    }

    /// Zoom dengan titik di bawah kursor tetap diam.
    pub(super) fn image_wheel(&mut self, delta: i16) {
        let canvas = self.layout.video_rect;
        let (mx, my) = self.mouse_pos;
        let Some(v) = self.image.as_mut() else {
            return;
        };
        let before = v.to_image(canvas, mx, my);
        let factor = if delta > 0 { 1.25 } else { 0.8 };
        let min = v.fit_scale(canvas).min(0.1);
        let next = (v.scale(canvas) * factor).clamp(min, 16.0);
        v.zoom = Some(next);
        let after = v.to_image(canvas, mx, my);
        v.center.0 += before.0 - after.0;
        v.center.1 += before.1 - after.1;
        self.invalidate_rect(canvas);
        self.invalidate_rect(self.layout.top_bar);
    }

    pub(super) fn image_specs(&self) -> Option<String> {
        let v = self.image.as_ref()?;
        let (w, h) = v.doc.size();
        let ext = v
            .doc
            .path
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        let mut s = format!(
            "{}x{}  |  {}  |  {}  |  {:.0}%",
            w,
            h,
            ext,
            format_bytes(v.doc.file_size),
            v.scale(self.layout.video_rect) * 100.0
        );
        if let Some(c) = v.crop {
            s.push_str(&format!("  |  crop {}x{}", c.w, c.h));
        }
        if v.doc.is_dirty() {
            s.push_str("  |  belum disimpan");
        }
        Some(s)
    }

    /// Isi tab Info saat gambar terbuka.
    pub(super) fn image_info_rows(&self) -> Option<Vec<(&'static str, String)>> {
        let v = self.image.as_ref()?;
        let (w, h) = v.doc.size();
        let file = v.doc.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Some(vec![
            ("File", file),
            ("Resolusi", format!("{} x {}", w, h)),
            ("Ukuran", format_bytes(v.doc.file_size)),
            ("Versi", format!("v{}", CURRENT_VERSION)),
        ])
    }

    /// Tombol toolbar, di tengah bar bawah.
    pub(super) fn image_toolbar(&self, bar: IRect) -> Vec<(IRect, HitId)> {
        let Some(v) = self.image.as_ref() else {
            return Vec::new();
        };
        use ImgBtn::*;
        let groups: &[&[(ImgBtn, i32)]] = if v.crop_mode {
            &[&[(Ratio, 92), (Apply, 64), (Cancel, 52)]]
        } else {
            &[
                &[(Prev, 26), (Next, 26)],
                &[(Crop, 42), (RotateL, 36), (RotateR, 36), (FlipH, 44), (FlipV, 44), (Gray, 36), (Half, 34)],
                &[(Undo, 40), (Fit, 30), (Actual, 38), (Save, 54)],
            ]
        };
        let gap = self.s(3);
        let group_gap = self.s(12);
        let total: i32 = groups
            .iter()
            .map(|g| g.iter().map(|b| self.s(b.1) + gap).sum::<i32>() - gap + group_gap)
            .sum::<i32>()
            - group_gap;
        let h = self.s(24);
        let mut x = bar.x + ((bar.w - total) / 2).max(self.s(4));
        let y = bar.y + (bar.h - h) / 2;
        let mut out = Vec::new();
        for g in groups {
            for &(btn, w) in *g {
                out.push((IRect::new(x, y, self.s(w), h), HitId::Image(btn)));
                x += self.s(w) + gap;
            }
            x += group_gap - gap;
        }
        out
    }

    pub(super) fn paint_image_toolbar(&self, hdc: HDC) {
        let Some(v) = self.image.as_ref() else {
            return;
        };
        let bar = self.layout.bottom_dock;
        fill_rect(hdc, bar, CS6_BAR);
        hline(hdc, bar.x, bar.right(), bar.y, CS6_GUTTER);
        for &(r, id) in &self.layout.hits {
            let HitId::Image(btn) = id else {
                continue;
            };
            let label = match btn {
                ImgBtn::Prev => "<".to_string(),
                ImgBtn::Next => ">".to_string(),
                ImgBtn::Crop => "Crop".to_string(),
                ImgBtn::Ratio => format!("Rasio: {}", RATIOS[v.ratio].0),
                ImgBtn::Apply => "Potong".to_string(),
                ImgBtn::Cancel => "Batal".to_string(),
                ImgBtn::RotateL => "-90°".to_string(),
                ImgBtn::RotateR => "+90°".to_string(),
                ImgBtn::FlipH => "Flip H".to_string(),
                ImgBtn::FlipV => "Flip V".to_string(),
                ImgBtn::Gray => "B/W".to_string(),
                ImgBtn::Half => "50%".to_string(),
                ImgBtn::Undo => "Undo".to_string(),
                ImgBtn::Fit => "Fit".to_string(),
                ImgBtn::Actual => "100%".to_string(),
                ImgBtn::Save => "Simpan".to_string(),
            };
            let enabled = btn != ImgBtn::Undo || v.doc.can_undo();
            draw_cs6_button(
                hdc,
                r,
                &label,
                self.fonts.ui_small,
                btn == ImgBtn::Apply,
                self.hover_id == id,
                enabled,
                AE_BLUE,
            );
        }
    }

    pub(super) fn paint_image(&self, hdc: HDC) {
        let canvas = self.layout.video_rect;
        let Some(v) = self.image.as_ref() else {
            return;
        };
        if canvas.w <= 0 || canvas.h <= 0 {
            return;
        }
        let s = v.scale(canvas);
        let dragging = matches!(v.drag, ImgDrag::Pan { .. });
        let key = (
            v.revision,
            canvas.w,
            canvas.h,
            s.to_bits(),
            v.center.0.to_bits(),
            v.center.1.to_bits(),
            dragging,
        );
        unsafe {
            let dc = CreateCompatibleDC(hdc);
            let mut cache = v.cache.borrow_mut();
            if cache.as_ref().is_none_or(|c| c.key != key) {
                // Skala ulang hanya bila tampilan berubah, bukan tiap repaint
                let bmp = CreateCompatibleBitmap(hdc, canvas.w, canvas.h);
                let old = SelectObject(dc, bmp);
                let local = IRect::new(0, 0, canvas.w, canvas.h);
                fill_rect(dc, local, CS6_COMP_BG);
                blit_image(dc, v, local, s, dragging);
                SelectObject(dc, old);
                *cache = Some(CanvasCache { bmp, key });
            }
            if let Some(c) = cache.as_ref() {
                let old = SelectObject(dc, c.bmp);
                BitBlt(hdc, canvas.x, canvas.y, canvas.w, canvas.h, dc, 0, 0, SRCCOPY);
                SelectObject(dc, old);
            }
            DeleteDC(dc);
        }

        if v.crop_mode {
            if let Some(r) = v.crop_screen_rect(canvas) {
                // Gelapkan area di luar seleksi
                let cx0 = r.x.clamp(canvas.x, canvas.right());
                let cx1 = r.right().clamp(canvas.x, canvas.right());
                let cy0 = r.y.clamp(canvas.y, canvas.bottom());
                let cy1 = r.bottom().clamp(canvas.y, canvas.bottom());
                dim(hdc, IRect::new(canvas.x, canvas.y, canvas.w, cy0 - canvas.y));
                dim(hdc, IRect::new(canvas.x, cy1, canvas.w, canvas.bottom() - cy1));
                dim(hdc, IRect::new(canvas.x, cy0, cx0 - canvas.x, cy1 - cy0));
                dim(hdc, IRect::new(cx1, cy0, canvas.right() - cx1, cy1 - cy0));
                stroke_rect(hdc, r, CS6_TEXT_BRIGHT);
                for i in 1..3 {
                    vline(hdc, r.x + r.w * i / 3, r.y, r.bottom(), CS6_TEXT_DIM);
                    hline(hdc, r.x, r.right(), r.y + r.h * i / 3, CS6_TEXT_DIM);
                }
                let k = self.s(8);
                for (px, py) in [(r.x, r.y), (r.right(), r.y), (r.x, r.bottom()), (r.right(), r.bottom())] {
                    fill_rect(hdc, IRect::new(px - k / 2, py - k / 2, k, k), AE_BLUE);
                }
            }
        }
    }
}

/// Gambar hanya bagian yang terlihat di kanvas.
fn blit_image(dc: HDC, v: &ImageView, canvas: IRect, s: f64, fast: bool) {
    let (iw, ih) = v.doc.size();
    let (ax, ay) = v.to_image(canvas, 0, 0);
    let (bx, by) = v.to_image(canvas, canvas.w, canvas.h);
    let x0 = ax.floor().clamp(0.0, iw as f64) as i32;
    let y0 = ay.floor().clamp(0.0, ih as f64) as i32;
    let x1 = bx.ceil().clamp(0.0, iw as f64) as i32;
    let y1 = by.ceil().clamp(0.0, ih as f64) as i32;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (dx0, dy0) = v.to_screen(canvas, x0 as f64, y0 as f64);
    let (dx1, dy1) = v.to_screen(canvas, x1 as f64, y1 as f64);
    unsafe {
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = iw as i32;
        // Negatif = baris atas dulu; data dimulai dari baris y0
        bi.bmiHeader.biHeight = -(y1 - y0);
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        // Halus saat diperkecil, tajam per piksel saat diperbesar
        SetStretchBltMode(dc, if s < 1.0 && !fast { HALFTONE } else { COLORONCOLOR });
        SetBrushOrgEx(dc, 0, 0, std::ptr::null_mut());
        StretchDIBits(
            dc,
            dx0,
            dy0,
            (dx1 - dx0).max(1),
            (dy1 - dy0).max(1),
            x0,
            0,
            x1 - x0,
            y1 - y0,
            v.bgra.as_ptr().add(y0 as usize * iw as usize * 4).cast(),
            &bi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}

fn dim(hdc: HDC, r: IRect) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    unsafe {
        let dc = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, 1, 1);
        let old = SelectObject(dc, bmp);
        SetPixel(dc, 0, 0, 0);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 150,
            AlphaFormat: 0,
        };
        AlphaBlend(hdc, r.x, r.y, r.w, r.h, dc, 0, 0, 1, 1, blend);
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
    }
}
