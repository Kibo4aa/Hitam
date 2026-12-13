//! Image mode for the egui front-end: zoom/pan, interactive crop and an editing toolbar.

use super::*;
use crate::image_doc::{ImageDoc, Op, PxRect, RATIOS, centered_crop, ratio_value, selection_rect};
use eframe::egui::{ColorImage, PointerButton, TextureFilter, TextureHandle, TextureOptions};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImgBtn {
    Prev,
    Next,
    Crop,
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

/// Action postponed until the user decides what to do with unsaved image changes.
pub(super) enum Pending {
    Media(PathBuf, bool),
    Item(usize),
    List(Vec<PathBuf>),
    Url(String),
    Close,
}

#[derive(Debug, Clone, Copy)]
enum Drag {
    None,
    Pan,
    /// Selection dragged from the anchor point (image pixels)
    Select { anchor: Vec2 },
    Move { grab: Vec2 },
}

/// Mapping between image pixels and screen points.
#[derive(Clone, Copy)]
struct Mapping {
    origin: Pos2,
    center: Vec2,
    scale: f32,
}

impl Mapping {
    fn to_screen(self, p: Vec2) -> Pos2 {
        self.origin + (p - self.center) * self.scale
    }

    fn to_image(self, p: Pos2) -> Vec2 {
        self.center + (p - self.origin) / self.scale
    }

    fn rect(self, c: PxRect) -> Rect {
        Rect::from_min_max(
            self.to_screen(Vec2::new(c.x as f32, c.y as f32)),
            self.to_screen(Vec2::new((c.x + c.w) as f32, (c.y + c.h) as f32)),
        )
    }
}

pub(super) struct ImageView {
    pub doc: ImageDoc,
    /// Screen pixels per image pixel; None = fit to the window
    zoom: Option<f32>,
    /// Image point at the center of the canvas
    center: Vec2,
    crop_mode: bool,
    crop: Option<PxRect>,
    ratio: usize,
    drag: Drag,
    texture: Option<TextureHandle>,
    /// The zoom currently shown, for the info line
    shown_percent: f32,
}

impl ImageView {
    fn new(doc: ImageDoc) -> Self {
        let mut v = Self {
            doc,
            zoom: None,
            center: Vec2::ZERO,
            crop_mode: false,
            crop: None,
            ratio: 0,
            drag: Drag::None,
            texture: None,
            shown_percent: 100.0,
        };
        v.recenter();
        v
    }

    /// Called whenever pixels change.
    fn refresh(&mut self) {
        self.recenter();
        self.crop = None;
        self.texture = None;
    }

    fn size_vec(&self) -> Vec2 {
        let (w, h) = self.doc.size();
        Vec2::new(w as f32, h as f32)
    }

    fn recenter(&mut self) {
        self.center = self.size_vec() / 2.0;
        self.zoom = None;
    }

    /// "Fit window" scale in screen points per image pixel; never enlarges past 100%.
    fn fit_scale(&self, canvas: Rect, ppp: f32) -> f32 {
        let s = self.size_vec();
        ((canvas.width() - 16.0).max(1.0) / s.x)
            .min((canvas.height() - 16.0).max(1.0) / s.y)
            .min(1.0 / ppp)
    }

    fn mapping(&self, canvas: Rect, ppp: f32) -> Mapping {
        Mapping {
            origin: canvas.center(),
            center: self.center,
            scale: self
                .zoom
                .map_or_else(|| self.fit_scale(canvas, ppp), |z| z / ppp),
        }
    }

    /// Zoom while the point under the cursor stays put.
    fn zoom_at(&mut self, canvas: Rect, ppp: f32, pointer: Pos2, factor: f32) {
        let map = self.mapping(canvas, ppp);
        let before = map.to_image(pointer);
        let min = (self.fit_scale(canvas, ppp) * ppp).min(0.1);
        self.zoom = Some((map.scale * ppp * factor).clamp(min, 16.0));
        let after = self.mapping(canvas, ppp).to_image(pointer);
        self.center += before - after;
    }

    fn default_crop(&self) -> Option<PxRect> {
        ratio_value(self.ratio, self.doc.size()).map(|r| centered_crop(self.doc.size(), r))
    }

    /// Corner = resize, inside = move, outside = new selection.
    fn begin_drag(&mut self, map: Mapping, start: Pos2) -> Drag {
        if !self.crop_mode {
            return Drag::Pan;
        }
        let p = map.to_image(start);
        let Some(c) = self.crop else {
            return Drag::Select { anchor: p };
        };
        let sr = map.rect(c);
        let near = |q: Pos2| (start.x - q.x).abs() <= 10.0 && (start.y - q.y).abs() <= 10.0;
        let (l, t) = (c.x as f32, c.y as f32);
        let (r, b) = (l + c.w as f32, t + c.h as f32);
        if near(sr.left_top()) {
            Drag::Select {
                anchor: Vec2::new(r, b),
            }
        } else if near(sr.right_top()) {
            Drag::Select {
                anchor: Vec2::new(l, b),
            }
        } else if near(sr.left_bottom()) {
            Drag::Select {
                anchor: Vec2::new(r, t),
            }
        } else if near(sr.right_bottom()) {
            Drag::Select {
                anchor: Vec2::new(l, t),
            }
        } else if sr.contains(start) {
            Drag::Move {
                grab: p - Vec2::new(l, t),
            }
        } else {
            self.crop = None;
            Drag::Select { anchor: p }
        }
    }

    fn cursor(&self, map: Mapping, canvas: Rect, pointer: Pos2) -> CursorIcon {
        if !self.crop_mode {
            let s = self.size_vec() * map.scale;
            return if s.x <= canvas.width() && s.y <= canvas.height() {
                CursorIcon::Default
            } else if matches!(self.drag, Drag::Pan) {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            };
        }
        let Some(c) = self.crop else {
            return CursorIcon::Crosshair;
        };
        let sr = map.rect(c);
        let near = |q: Pos2| (pointer.x - q.x).abs() <= 10.0 && (pointer.y - q.y).abs() <= 10.0;
        if near(sr.left_top()) || near(sr.right_bottom()) {
            CursorIcon::ResizeNwSe
        } else if near(sr.right_top()) || near(sr.left_bottom()) {
            CursorIcon::ResizeNeSw
        } else if sr.contains(pointer) {
            CursorIcon::Move
        } else {
            CursorIcon::Crosshair
        }
    }

    fn texture_id(&mut self, ctx: &egui::Context) -> egui::TextureId {
        if let Some(t) = &self.texture {
            return t.id();
        }
        let max = ctx.input(|i| i.max_texture_side).max(1024) as u32;
        let full = self.doc.pixels();
        let longest = full.width().max(full.height());
        // Huge images are downscaled for display only; saving keeps the full size
        let shrunk = (longest > max).then(|| {
            let f = max as f64 / longest as f64;
            image::imageops::resize(
                full,
                ((full.width() as f64 * f) as u32).max(1),
                ((full.height() as f64 * f) as u32).max(1),
                image::imageops::FilterType::Triangle,
            )
        });
        let img = shrunk.as_ref().unwrap_or(full);
        let w = img.width() as usize;
        // Checkerboard behind transparent areas
        let pixels: Vec<Color32> = img
            .as_raw()
            .chunks_exact(4)
            .enumerate()
            .map(|(i, p)| {
                let a = p[3] as u32;
                if a == 255 {
                    return Color32::from_rgb(p[0], p[1], p[2]);
                }
                let bg = if ((i % w) / 8 + (i / w) / 8) % 2 == 0 { 90 } else { 120 };
                let mix = |c: u8| ((c as u32 * a + bg * (255 - a)) / 255) as u8;
                Color32::from_rgb(mix(p[0]), mix(p[1]), mix(p[2]))
            })
            .collect();
        let handle = ctx.load_texture(
            "hitam_image",
            ColorImage::new([w, img.height() as usize], pixels),
            TextureOptions {
                // Smooth when shrunk, crisp pixels when enlarged
                magnification: TextureFilter::Nearest,
                minification: TextureFilter::Linear,
                mipmap_mode: Some(TextureFilter::Linear),
                ..Default::default()
            },
        );
        let id = handle.id();
        self.texture = Some(handle);
        id
    }
}

impl HitamApp {
    pub(super) fn open_image(&mut self, path: PathBuf) {
        match ImageDoc::load(&path) {
            Ok(doc) => {
                if let Some(p) = self.player.as_mut() {
                    p.stop();
                }
                self.show_trim = false;
                self.image = Some(ImageView::new(doc));
            }
            Err(e) => self.show_toast(e),
        }
        self.last_interaction = Instant::now();
    }

    pub(super) fn image_is_dirty(&self) -> bool {
        self.image.as_ref().is_some_and(|v| v.doc.is_dirty())
    }

    pub(super) fn is_cropping(&self) -> bool {
        self.image.as_ref().is_some_and(|v| v.crop_mode)
    }

    /// true = the image has unsaved changes; the action waits for the user's answer.
    pub(super) fn hold_for_unsaved(&mut self, action: impl FnOnce() -> Pending) -> bool {
        if !self.image_is_dirty() {
            return false;
        }
        self.pending_discard = Some(action());
        true
    }

    pub(super) fn draw_discard_prompt(&mut self, ctx: &egui::Context) {
        if self.pending_discard.is_none() {
            return;
        }
        let mut answer = None;
        egui::Modal::new(Id::unique("cs6_discard")).show(ctx, |ui| {
            ui.set_max_width(320.0);
            ui.label(RichText::new("The image has unsaved changes. Discard them?").color(CS6_TEXT_BRIGHT));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if cs6_btn(ui, "Discard", false, AE_RED).clicked() {
                    answer = Some(true);
                }
                if cs6_btn(ui, "Cancel", true, AE_BLUE).clicked() {
                    answer = Some(false);
                }
            });
        });
        match answer {
            Some(true) => {
                let Some(action) = self.pending_discard.take() else {
                    return;
                };
                self.image = None;
                match action {
                    Pending::Media(path, populate) => self.open_media_file(path, populate),
                    Pending::Item(i) => self.play_index(i),
                    Pending::List(files) => self.open_list(files),
                    Pending::Url(url) => self.open_url(&url),
                    Pending::Close => ctx.send_viewport_cmd(ViewportCommand::Close),
                }
                ctx.request_repaint();
            }
            Some(false) => {
                self.pending_discard = None;
                ctx.request_repaint();
            }
            None => {}
        }
    }

    pub(super) fn save_image(&mut self) {
        let Some(v) = self.image.as_ref() else {
            return;
        };
        let src = v.doc.path.clone();
        let (name, ext) = v.doc.suggested_name();
        // First filter = the original format
        let mut filters = [
            ("PNG", "png"),
            ("JPEG", "jpg"),
            ("WebP (lossless)", "webp"),
            ("Bitmap", "bmp"),
        ];
        filters.sort_by_key(|f| f.1 != ext);
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save Image")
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
                self.show_toast("Image saved");
            }
            Err(e) => self.show_toast(format!("Save failed: {}", e)),
        }
    }

    fn image_op(&mut self, op: Op) {
        if let Some(v) = self.image.as_mut() {
            v.doc.push(op);
            v.crop_mode = false;
            v.refresh();
        }
    }

    pub(super) fn image_action(&mut self, btn: ImgBtn) {
        match btn {
            ImgBtn::Prev => self.play_prev(),
            ImgBtn::Next => self.play_next(),
            ImgBtn::RotateL => self.image_op(Op::RotateCcw),
            ImgBtn::RotateR => self.image_op(Op::RotateCw),
            ImgBtn::FlipH => self.image_op(Op::FlipH),
            ImgBtn::FlipV => self.image_op(Op::FlipV),
            ImgBtn::Gray => self.image_op(Op::Grayscale),
            ImgBtn::Half => self.image_op(Op::Half),
            ImgBtn::Save => self.save_image(),
            ImgBtn::Undo => {
                if let Some(v) = self.image.as_mut() {
                    if v.doc.undo() {
                        v.refresh();
                    }
                }
            }
            ImgBtn::Apply => match self.image.as_ref().and_then(|v| v.crop) {
                Some(r) => self.image_op(Op::Crop(r)),
                None => self.show_toast("Drag to select the area to crop first"),
            },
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
    }

    pub(super) fn image_shortcuts(&mut self, ctx: &egui::Context) {
        let cropping = self.is_cropping();
        let btn = ctx.input(|i| {
            let key = |k| i.key_pressed(k);
            if i.modifiers.command || i.modifiers.ctrl {
                if key(Key::S) {
                    Some(ImgBtn::Save)
                } else if key(Key::Z) {
                    Some(ImgBtn::Undo)
                } else {
                    None
                }
            } else if cropping && key(Key::Enter) {
                Some(ImgBtn::Apply)
            } else if key(Key::ArrowLeft) || key(Key::PageUp) {
                Some(ImgBtn::Prev)
            } else if key(Key::ArrowRight) || key(Key::PageDown) || key(Key::Space) {
                Some(ImgBtn::Next)
            } else if key(Key::C) {
                Some(ImgBtn::Crop)
            } else if key(Key::R) {
                Some(if i.modifiers.shift { ImgBtn::RotateL } else { ImgBtn::RotateR })
            } else if key(Key::H) {
                Some(ImgBtn::FlipH)
            } else if key(Key::V) {
                Some(ImgBtn::FlipV)
            } else if key(Key::Num0) {
                Some(ImgBtn::Fit)
            } else if key(Key::Num1) {
                Some(ImgBtn::Actual)
            } else {
                None
            }
        });
        if let Some(btn) = btn {
            self.last_interaction = Instant::now();
            self.image_action(btn);
        }
    }

    pub(super) fn draw_image(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, canvas: Rect) {
        let response = ui.allocate_rect(canvas, Sense::click_and_drag());
        let ppp = ctx.pixels_per_point();
        let Some(v) = self.image.as_mut() else {
            return;
        };
        let texture = v.texture_id(ctx);

        if response.hovered() {
            let (scroll, pinch, pointer) = ctx.input(|i| {
                (i.smooth_scroll_delta.y, i.zoom_delta(), i.pointer.hover_pos())
            });
            // Trackpad pinch / Ctrl+scroll, or a plain mouse wheel
            let factor = if pinch != 1.0 { pinch } else { (scroll / 200.0).exp() };
            if let Some(p) = pointer {
                if factor != 1.0 {
                    v.zoom_at(canvas, ppp, p, factor);
                }
            }
        }

        let map = v.mapping(canvas, ppp);
        if response.drag_started_by(PointerButton::Primary) {
            let start = ctx
                .input(|i| i.pointer.press_origin())
                .unwrap_or_else(|| canvas.center());
            v.drag = v.begin_drag(map, start);
        }
        if let Some(pos) = response.interact_pointer_pos() {
            if response.dragged_by(PointerButton::Primary) {
                let size = v.size_vec();
                match v.drag {
                    Drag::None => {}
                    Drag::Pan => {
                        // Panning only works when the image is larger than the canvas
                        let d = response.drag_delta() / map.scale;
                        if size.x * map.scale > canvas.width() {
                            v.center.x = (v.center.x - d.x).clamp(0.0, size.x);
                        }
                        if size.y * map.scale > canvas.height() {
                            v.center.y = (v.center.y - d.y).clamp(0.0, size.y);
                        }
                    }
                    Drag::Select { anchor } => {
                        let cur = map.to_image(pos);
                        let ratio = ratio_value(v.ratio, v.doc.size());
                        v.crop = selection_rect(
                            (anchor.x as f64, anchor.y as f64),
                            (cur.x as f64, cur.y as f64),
                            v.doc.size(),
                            ratio,
                        );
                    }
                    Drag::Move { grab } => {
                        let at = map.to_image(pos) - grab;
                        let (w, h) = v.doc.size();
                        if let Some(c) = v.crop.as_mut() {
                            c.x = at.x.round().clamp(0.0, (w - c.w) as f32) as u32;
                            c.y = at.y.round().clamp(0.0, (h - c.h) as f32) as u32;
                        }
                    }
                }
            } else if response.clicked() && v.crop_mode {
                // Clicking outside the selection clears it
                if v.crop.is_some_and(|c| !map.rect(c).expand(10.0).contains(pos)) {
                    v.crop = None;
                }
            }
        }
        if response.drag_stopped() {
            v.drag = Drag::None;
        }

        let map = v.mapping(canvas, ppp);
        let painter = ui.painter_at(canvas);
        painter.image(
            texture,
            Rect::from_min_max(map.to_screen(Vec2::ZERO), map.to_screen(v.size_vec())),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );

        if v.crop_mode {
            if let Some(c) = v.crop {
                paint_crop_overlay(&painter, canvas, map.rect(c));
            }
        }

        let percent = map.scale * ppp * 100.0;
        if (percent - v.shown_percent).abs() > 0.5 {
            v.shown_percent = percent;
            ctx.request_repaint();
        }
        if response.hovered() || response.dragged() {
            if let Some(p) = ctx.input(|i| i.pointer.hover_pos()) {
                ctx.set_cursor_icon(v.cursor(map, canvas, p));
            }
        }
        if response.double_clicked() {
            self.toggle_fullscreen(ctx);
        }
    }

    pub(super) fn draw_image_toolbar(&mut self, ui: &mut egui::Ui) {
        let Some(v) = self.image.as_ref() else {
            return;
        };
        let (crop_mode, can_undo, ratio) = (v.crop_mode, v.doc.can_undo(), v.ratio);
        let mut clicked = None;
        let mut new_ratio = None;

        egui::Panel::bottom("cs6_image_bar")
            .exact_size(40.0)
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(CS6_BAR)
                    .inner_margin(Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter()
                    .hline(r.x_range(), r.top(), Stroke::new(1.0, CS6_GUTTER));
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    // Center the row using last frame's width
                    let id = ui.scope_id().with("row_width");
                    let last: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
                    ui.add_space(((ui.available_width() - last) / 2.0).max(0.0));
                    let start = ui.cursor().left();

                    let mut button = |ui: &mut egui::Ui, btn: ImgBtn, label: &str, active: bool| {
                        if cs6_btn(ui, label, active, AE_BLUE).clicked() {
                            clicked = Some(btn);
                        }
                    };
                    if crop_mode {
                        ui.menu_button(format!("Ratio: {}", RATIOS[ratio].0), |ui| {
                            for (i, (label, _)) in RATIOS.iter().enumerate() {
                                if ui.radio(i == ratio, *label).clicked() {
                                    new_ratio = Some(i);
                                    ui.close();
                                }
                            }
                        });
                        button(ui, ImgBtn::Apply, "Apply", true);
                        button(ui, ImgBtn::Cancel, "Cancel", false);
                    } else {
                        button(ui, ImgBtn::Prev, "<", false);
                        button(ui, ImgBtn::Next, ">", false);
                        ui.add_space(9.0);
                        button(ui, ImgBtn::Crop, "Crop", false);
                        button(ui, ImgBtn::RotateL, "-90°", false);
                        button(ui, ImgBtn::RotateR, "+90°", false);
                        button(ui, ImgBtn::FlipH, "Flip H", false);
                        button(ui, ImgBtn::FlipV, "Flip V", false);
                        button(ui, ImgBtn::Gray, "B/W", false);
                        button(ui, ImgBtn::Half, "50%", false);
                        ui.add_space(9.0);
                        ui.add_enabled_ui(can_undo, |ui| button(ui, ImgBtn::Undo, "Undo", false));
                        button(ui, ImgBtn::Fit, "Fit", false);
                        button(ui, ImgBtn::Actual, "100%", false);
                        button(ui, ImgBtn::Save, "Save", false);
                    }

                    let width = ui.cursor().left() - start;
                    if (width - last).abs() > 0.5 {
                        ui.data_mut(|d| d.insert_temp(id, width));
                        ui.ctx().request_repaint();
                    }
                });
            });

        if let Some(i) = new_ratio {
            if let Some(v) = self.image.as_mut() {
                v.ratio = i;
                v.crop = v.default_crop();
            }
        }
        if let Some(btn) = clicked {
            self.image_action(btn);
        }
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
            v.shown_percent
        );
        if let Some(c) = v.crop {
            s.push_str(&format!("  |  crop {}x{}", c.w, c.h));
        }
        if v.doc.is_dirty() {
            s.push_str("  |  unsaved");
        }
        Some(s)
    }

    /// Info tab contents while an image is open.
    pub(super) fn image_info_rows(&self) -> Option<Vec<(&'static str, String)>> {
        let v = self.image.as_ref()?;
        let (w, h) = v.doc.size();
        let file = v.doc.path.file_name().unwrap_or_default().to_string_lossy();
        Some(vec![
            ("File", truncate_text(&file, 24)),
            ("Resolution", format!("{} x {}", w, h)),
            ("Size", format_bytes(v.doc.file_size)),
            ("Version", format!("v{}", CURRENT_VERSION)),
        ])
    }
}

/// Dims outside the selection and draws thirds lines and corner handles.
fn paint_crop_overlay(painter: &egui::Painter, canvas: Rect, r: Rect) {
    let shade = Color32::from_black_alpha(150);
    let inner = r.intersect(canvas);
    for part in [
        Rect::from_min_max(canvas.min, Pos2::new(canvas.right(), inner.top())),
        Rect::from_min_max(Pos2::new(canvas.left(), inner.bottom()), canvas.max),
        Rect::from_min_max(
            Pos2::new(canvas.left(), inner.top()),
            Pos2::new(inner.left(), inner.bottom()),
        ),
        Rect::from_min_max(
            Pos2::new(inner.right(), inner.top()),
            Pos2::new(canvas.right(), inner.bottom()),
        ),
    ] {
        if part.is_positive() {
            painter.rect_filled(part, CornerRadius::ZERO, shade);
        }
    }
    painter.rect_stroke(
        r,
        CornerRadius::ZERO,
        Stroke::new(1.0, CS6_TEXT_BRIGHT),
        StrokeKind::Inside,
    );
    let thirds = Stroke::new(1.0, CS6_TEXT_DIM);
    for i in 1..3 {
        let f = i as f32 / 3.0;
        painter.vline(r.left() + r.width() * f, r.y_range(), thirds);
        painter.hline(r.x_range(), r.top() + r.height() * f, thirds);
    }
    for p in [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()] {
        painter.rect_filled(
            Rect::from_center_size(p, Vec2::splat(8.0)),
            CornerRadius::ZERO,
            AE_BLUE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &egui::Context, app: &mut HitamApp, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            let canvas = ui.max_rect();
            app.draw_image(ui, &ctx, canvas);
        });
        // Headless test without a GPU: texture uploads are deliberately dropped
        output.textures_delta.clear();
    }

    fn drag(ctx: &egui::Context, app: &mut HitamApp, from: (f32, f32), to: (f32, f32)) {
        let at = |p: (f32, f32)| Pos2::new(p.0, p.1);
        let button = |p: (f32, f32), pressed| egui::Event::PointerButton {
            pos: at(p),
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let mid = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        frame(ctx, app, vec![egui::Event::PointerMoved(at(from))]);
        frame(ctx, app, vec![button(from, true)]);
        frame(ctx, app, vec![egui::Event::PointerMoved(at(mid))]);
        frame(ctx, app, vec![egui::Event::PointerMoved(at(to))]);
        frame(ctx, app, vec![button(to, false)]);
    }

    #[test]
    fn dragging_selects_moves_resizes_and_guards_unsaved_crop() {
        let src = std::env::temp_dir().join(format!("hitam_ui_{}.png", std::process::id()));
        image::RgbaImage::from_pixel(400, 200, image::Rgba([200, 0, 0, 255]))
            .save(&src)
            .unwrap();
        let ctx = egui::Context::default();
        let mut app = HitamApp::blank(&ctx);
        app.open_media_file(src.clone(), true);
        app.image_action(ImgBtn::Crop);
        frame(&ctx, &mut app, Vec::new());

        // 800x600 canvas, 400x200 image at 100%: its top-left corner is at (200, 200)
        let crop = |app: &HitamApp| app.image.as_ref().unwrap().crop;
        drag(&ctx, &mut app, (250.0, 220.0), (450.0, 320.0));
        assert_eq!(crop(&app), Some(PxRect { x: 50, y: 20, w: 200, h: 100 }));
        drag(&ctx, &mut app, (350.0, 270.0), (380.0, 280.0));
        assert_eq!(crop(&app), Some(PxRect { x: 80, y: 30, w: 200, h: 100 }));
        drag(&ctx, &mut app, (480.0, 330.0), (500.0, 350.0));
        assert_eq!(crop(&app), Some(PxRect { x: 80, y: 30, w: 220, h: 120 }));

        app.image_action(ImgBtn::Apply);
        assert_eq!(app.image.as_ref().unwrap().doc.size(), (220, 120));

        // Opening another file is held while the crop is unsaved
        app.open_media_file(PathBuf::from("other.mp4"), true);
        assert!(app.pending_discard.is_some() && app.image.is_some());

        app.image_action(ImgBtn::Undo);
        assert!(!app.image_is_dirty());
        let _ = std::fs::remove_file(src);
    }
}
