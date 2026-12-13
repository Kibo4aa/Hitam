use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

// Adobe After Effects CS6 Dark Graphite Palette (Win32 COLORREF 0x00BBGGRR)
pub const CS6_GUTTER: u32 = rgb(20, 20, 20);
pub const CS6_COMP_BG: u32 = rgb(12, 12, 12);
pub const CS6_WELL: u32 = rgb(26, 26, 26);
pub const CS6_BAR: u32 = rgb(38, 38, 38);
pub const CS6_PANEL: u32 = rgb(45, 45, 45);
pub const CS6_PANEL_ALT: u32 = rgb(39, 39, 39);
pub const CS6_RAISED: u32 = rgb(62, 62, 62);
pub const CS6_RAISED_HOVER: u32 = rgb(76, 76, 76);
pub const CS6_PRESSED: u32 = rgb(30, 30, 30);
pub const CS6_BEVEL_HI: u32 = rgb(88, 88, 88);
pub const CS6_BEVEL_LO: u32 = rgb(22, 22, 22);
pub const CS6_LINE_SUBTLE: u32 = rgb(58, 58, 58);

pub const CS6_TEXT: u32 = rgb(212, 212, 212);
pub const CS6_TEXT_BRIGHT: u32 = rgb(242, 242, 242);
pub const CS6_TEXT_DIM: u32 = rgb(140, 140, 140);
pub const CS6_TEXT_DISABLED: u32 = rgb(94, 94, 94);

pub const AE_BLUE: u32 = rgb(82, 173, 255);
pub const AE_GOLD: u32 = rgb(232, 158, 46);
pub const AE_CTI_RED: u32 = rgb(222, 68, 56);
pub const AE_FOOTAGE_BAR: u32 = rgb(70, 102, 132);
pub const AE_FOOTAGE_HI: u32 = rgb(104, 140, 172);
pub const AE_FOOTAGE_DIM: u32 = rgb(42, 50, 58);
pub const AE_WORKAREA_BAR: u32 = rgb(88, 96, 106);
pub const AE_GREEN: u32 = rgb(86, 198, 114);
pub const AE_RED: u32 = rgb(232, 86, 82);
pub const AE_PURPLE: u32 = rgb(154, 144, 238);
pub const AE_PURPLE_BG: u32 = rgb(34, 28, 54);

#[derive(Debug, Clone, Copy)]
pub enum VecIcon {
    Play,
    Pause,
    Prev,
    Next,
    FrameBack,
    FrameFwd,
    Speaker,
    Muted,
    Trim,
    Fullscreen,
    Loop,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl IRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub const fn right(&self) -> i32 {
        self.x + self.w
    }
    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub const fn cx(&self) -> i32 {
        self.x + self.w / 2
    }
    pub const fn cy(&self) -> i32 {
        self.y + self.h / 2
    }
    pub const fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    pub const fn to_win(&self) -> RECT {
        RECT {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

pub struct FontPack {
    pub ui: HFONT,
    pub ui_bold: HFONT,
    pub ui_small: HFONT,
    pub ui_title: HFONT,
    pub mono: HFONT,
    pub mono_small: HFONT,
    pub mono_lcd: HFONT,
}

impl FontPack {
    pub fn new(dpi: u32) -> Self {
        let scale = |px: i32| -((px * dpi as i32 + 48) / 96);
        Self {
            ui: create_font("Segoe UI", scale(12), FW_NORMAL as i32),
            ui_bold: create_font("Segoe UI", scale(12), FW_SEMIBOLD as i32),
            ui_small: create_font("Segoe UI", scale(11), FW_NORMAL as i32),
            ui_title: create_font("Segoe UI", scale(22), FW_BOLD as i32),
            mono: create_font("Consolas", scale(11), FW_NORMAL as i32),
            mono_small: create_font("Consolas", scale(10), FW_NORMAL as i32),
            mono_lcd: create_font("Consolas", scale(13), FW_BOLD as i32),
        }
    }
}

impl Drop for FontPack {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.ui,
                self.ui_bold,
                self.ui_small,
                self.ui_title,
                self.mono,
                self.mono_small,
                self.mono_lcd,
            ] {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
        }
    }
}

fn create_font(name: &str, height: i32, weight: i32) -> HFONT {
    let wide = to_wide(name);
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            wide.as_ptr(),
        )
    }
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn fill_rect(hdc: HDC, r: IRect, color: u32) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    unsafe {
        let brush = CreateSolidBrush(color);
        let wr = r.to_win();
        FillRect(hdc, &wr, brush);
        DeleteObject(brush);
    }
}

pub fn stroke_rect(hdc: HDC, r: IRect, color: u32) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    hline(hdc, r.x, r.right(), r.y, color);
    hline(hdc, r.x, r.right(), r.bottom() - 1, color);
    vline(hdc, r.x, r.y, r.bottom(), color);
    vline(hdc, r.right() - 1, r.y, r.bottom(), color);
}

pub fn hline(hdc: HDC, x1: i32, x2: i32, y: i32, color: u32) {
    if x2 <= x1 {
        return;
    }
    fill_rect(hdc, IRect::new(x1, y, x2 - x1, 1), color);
}

pub fn vline(hdc: HDC, x: i32, y1: i32, y2: i32, color: u32) {
    if y2 <= y1 {
        return;
    }
    fill_rect(hdc, IRect::new(x, y1, 1, y2 - y1), color);
}

pub fn line_seg(hdc: HDC, x1: i32, y1: i32, x2: i32, y2: i32, width: i32, color: u32) {
    unsafe {
        let pen = CreatePen(PS_SOLID, width, color);
        let old = SelectObject(hdc, pen);
        MoveToEx(hdc, x1, y1, std::ptr::null_mut());
        LineTo(hdc, x2, y2);
        SelectObject(hdc, old);
        DeleteObject(pen);
    }
}

pub fn fill_poly(hdc: HDC, pts: &[POINT], fill: u32, stroke: Option<u32>) {
    unsafe {
        let brush = CreateSolidBrush(fill);
        let old_brush = SelectObject(hdc, brush);
        let pen = match stroke {
            Some(c) => CreatePen(PS_SOLID, 1, c),
            None => GetStockObject(NULL_PEN),
        };
        let old_pen = SelectObject(hdc, pen);
        Polygon(hdc, pts.as_ptr(), pts.len() as i32);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(brush);
        if stroke.is_some() {
            DeleteObject(pen);
        }
    }
}

pub fn draw_text(hdc: HDC, r: IRect, text: &str, font: HFONT, color: u32, flags: u32) {
    if text.is_empty() || r.w <= 0 || r.h <= 0 {
        return;
    }
    let wide = to_wide(text);
    let mut wr = r.to_win();
    unsafe {
        let old_font = SelectObject(hdc, font);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, color);
        DrawTextW(
            hdc,
            wide.as_ptr(),
            (wide.len() - 1) as i32,
            &mut wr,
            flags | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(hdc, old_font);
    }
}

pub fn measure_text_width(hdc: HDC, text: &str, font: HFONT) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let wide = to_wide(text);
    let mut wr = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe {
        let old_font = SelectObject(hdc, font);
        DrawTextW(
            hdc,
            wide.as_ptr(),
            (wide.len() - 1) as i32,
            &mut wr,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(hdc, old_font);
    }
    wr.right - wr.left
}

pub fn draw_cs6_button_bg(
    hdc: HDC,
    r: IRect,
    active: bool,
    hovered: bool,
    enabled: bool,
    accent: u32,
) {
    let fill = if !enabled {
        rgb(48, 48, 48)
    } else if active {
        CS6_PRESSED
    } else if hovered {
        CS6_RAISED_HOVER
    } else {
        CS6_RAISED
    };
    fill_rect(hdc, r, fill);

    if active && enabled {
        hline(hdc, r.x + 1, r.right() - 1, r.y + 1, rgb(16, 16, 16));
        fill_rect(hdc, IRect::new(r.x + 1, r.bottom() - 2, r.w - 2, 2), accent);
    } else if enabled {
        let hi = if hovered { rgb(106, 106, 106) } else { CS6_BEVEL_HI };
        hline(hdc, r.x + 1, r.right() - 1, r.y + 1, hi);
    }

    let border = if active && enabled {
        accent
    } else if hovered && enabled {
        rgb(96, 96, 96)
    } else {
        CS6_BEVEL_LO
    };
    stroke_rect(hdc, r, border);
}

pub fn draw_cs6_button(
    hdc: HDC,
    r: IRect,
    label: &str,
    font: HFONT,
    active: bool,
    hovered: bool,
    enabled: bool,
    accent: u32,
) {
    draw_cs6_button_bg(hdc, r, active, hovered, enabled, accent);
    let col = if !enabled {
        CS6_TEXT_DISABLED
    } else if active {
        accent
    } else if hovered {
        CS6_TEXT_BRIGHT
    } else {
        CS6_TEXT
    };
    draw_text(hdc, r, label, font, col, DT_CENTER | DT_VCENTER);
}

pub fn draw_cs6_accent_button(
    hdc: HDC,
    r: IRect,
    label: &str,
    font: HFONT,
    bg: u32,
    text_col: u32,
    hovered: bool,
    enabled: bool,
) {
    let fill = if !enabled {
        rgb(52, 52, 52)
    } else if hovered {
        brighten(bg, 18)
    } else {
        bg
    };
    fill_rect(hdc, r, fill);
    if enabled {
        hline(hdc, r.x + 1, r.right() - 1, r.y + 1, brighten(bg, 38));
    }
    stroke_rect(hdc, r, CS6_BEVEL_LO);
    draw_text(
        hdc,
        r,
        label,
        font,
        if enabled { text_col } else { CS6_TEXT_DISABLED },
        DT_CENTER | DT_VCENTER,
    );
}

pub fn draw_vec_icon(hdc: HDC, cx: i32, cy: i32, icon: VecIcon, col: u32) {
    match icon {
        VecIcon::Play => {
            let pts = [
                POINT { x: cx - 3, y: cy - 5 },
                POINT { x: cx - 3, y: cy + 5 },
                POINT { x: cx + 5, y: cy },
            ];
            fill_poly(hdc, &pts, col, None);
        }
        VecIcon::Pause => {
            fill_rect(hdc, IRect::new(cx - 4, cy - 4, 3, 9), col);
            fill_rect(hdc, IRect::new(cx + 1, cy - 4, 3, 9), col);
        }
        VecIcon::Prev => {
            fill_rect(hdc, IRect::new(cx - 5, cy - 4, 2, 9), col);
            let pts = [
                POINT { x: cx + 4, y: cy - 4 },
                POINT { x: cx + 4, y: cy + 4 },
                POINT { x: cx - 2, y: cy },
            ];
            fill_poly(hdc, &pts, col, None);
        }
        VecIcon::Next => {
            fill_rect(hdc, IRect::new(cx + 3, cy - 4, 2, 9), col);
            let pts = [
                POINT { x: cx - 4, y: cy - 4 },
                POINT { x: cx - 4, y: cy + 4 },
                POINT { x: cx + 2, y: cy },
            ];
            fill_poly(hdc, &pts, col, None);
        }
        VecIcon::FrameBack => {
            let pts = [
                POINT { x: cx + 1, y: cy - 4 },
                POINT { x: cx + 1, y: cy + 4 },
                POINT { x: cx - 4, y: cy },
            ];
            fill_poly(hdc, &pts, col, None);
            fill_rect(hdc, IRect::new(cx + 3, cy - 4, 2, 9), col);
        }
        VecIcon::FrameFwd => {
            let pts = [
                POINT { x: cx - 1, y: cy - 4 },
                POINT { x: cx - 1, y: cy + 4 },
                POINT { x: cx + 4, y: cy },
            ];
            fill_poly(hdc, &pts, col, None);
            fill_rect(hdc, IRect::new(cx - 5, cy - 4, 2, 9), col);
        }
        VecIcon::Speaker => {
            fill_rect(hdc, IRect::new(cx - 6, cy - 2, 3, 5), col);
            let pts = [
                POINT { x: cx - 3, y: cy - 2 },
                POINT { x: cx + 1, y: cy - 5 },
                POINT { x: cx + 1, y: cy + 5 },
                POINT { x: cx - 3, y: cy + 2 },
            ];
            fill_poly(hdc, &pts, col, None);
            vline(hdc, cx + 3, cy - 2, cy + 3, col);
            vline(hdc, cx + 5, cy - 4, cy + 5, col);
        }
        VecIcon::Muted => {
            fill_rect(hdc, IRect::new(cx - 6, cy - 2, 3, 5), col);
            let pts = [
                POINT { x: cx - 3, y: cy - 2 },
                POINT { x: cx + 1, y: cy - 5 },
                POINT { x: cx + 1, y: cy + 5 },
                POINT { x: cx - 3, y: cy + 2 },
            ];
            fill_poly(hdc, &pts, col, None);
            line_seg(hdc, cx + 3, cy - 3, cx + 7, cy + 3, 1, col);
            line_seg(hdc, cx + 7, cy - 3, cx + 3, cy + 3, 1, col);
        }
        VecIcon::Trim => {
            // Crisp AE Work Area brackets [ ]
            fill_rect(hdc, IRect::new(cx - 4, cy - 4, 2, 9), col);
            fill_rect(hdc, IRect::new(cx - 4, cy - 4, 4, 1), col);
            fill_rect(hdc, IRect::new(cx - 4, cy + 4, 4, 1), col);
            fill_rect(hdc, IRect::new(cx + 3, cy - 4, 2, 9), col);
            fill_rect(hdc, IRect::new(cx + 1, cy - 4, 4, 1), col);
            fill_rect(hdc, IRect::new(cx + 1, cy + 4, 4, 1), col);
        }
        VecIcon::Loop => {
            // Two arrows chasing each other: top one points right, bottom one points left
            hline(hdc, cx - 5, cx + 2, cy - 3, col);
            vline(hdc, cx - 5, cy - 3, cy + 1, col);
            let right = [
                POINT { x: cx + 2, y: cy - 5 },
                POINT { x: cx + 2, y: cy - 1 },
                POINT { x: cx + 5, y: cy - 3 },
            ];
            fill_poly(hdc, &right, col, Some(col));
            hline(hdc, cx - 1, cx + 6, cy + 3, col);
            vline(hdc, cx + 5, cy, cy + 4, col);
            let left = [
                POINT { x: cx - 2, y: cy + 1 },
                POINT { x: cx - 2, y: cy + 5 },
                POINT { x: cx - 5, y: cy + 3 },
            ];
            fill_poly(hdc, &left, col, Some(col));
        }
        VecIcon::Fullscreen => {
            let d = 5;
            // TL
            hline(hdc, cx - d, cx - d + 4, cy - d, col);
            vline(hdc, cx - d, cy - d, cy - d + 4, col);
            // TR
            hline(hdc, cx + d - 3, cx + d + 1, cy - d, col);
            vline(hdc, cx + d, cy - d, cy - d + 4, col);
            // BL
            hline(hdc, cx - d, cx - d + 4, cy + d, col);
            vline(hdc, cx - d, cy + d - 3, cy + d + 1, col);
            // BR
            hline(hdc, cx + d - 3, cx + d + 1, cy + d, col);
            vline(hdc, cx + d, cy + d - 3, cy + d + 1, col);
        }
    }
}

pub fn draw_cs6_vsep(hdc: HDC, x: i32, y: i32, h: i32) {
    vline(hdc, x, y, y + h, CS6_BEVEL_LO);
    vline(hdc, x + 1, y, y + h, CS6_LINE_SUBTLE);
}

fn brighten(color: u32, delta: u8) -> u32 {
    let r = ((color & 0xFF) as u8).saturating_add(delta);
    let g = (((color >> 8) & 0xFF) as u8).saturating_add(delta);
    let b = (((color >> 16) & 0xFF) as u8).saturating_add(delta);
    rgb(r, g, b)
}
