#![windows_subsystem = "windows"]
// spacescan GUI —— 原生 Win32 + GDI，无第三方依赖
// 仿 SpaceSniffer 的嵌套 treemap，外加右侧详情面板、可点击面包屑、渐变块、悬停提示
mod scan;

use scan::{fmt_size, pick_folder, run_scan, Counters, ScanResult};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

// ---------------- Win32 类型 ----------------
type Hwnd = isize;
type Hinstance = isize;
type Hdc = isize;
type Hbrush = isize;
type Hfont = isize;
type Hbitmap = isize;
type Hmenu = isize;
type Hrgn = isize;
type Lresult = isize;
type Wparam = usize;
type Lparam = isize;

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Rect {
    fn w(&self) -> i32 {
        self.right - self.left
    }
    fn h(&self) -> i32 {
        self.bottom - self.top
    }
    fn has(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

#[repr(C)]
struct PaintStruct {
    hdc: Hdc,
    f_erase: i32,
    rc_paint: Rect,
    f_restore: i32,
    f_inc_update: i32,
    rgb_reserved: [u8; 32],
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    w_param: Wparam,
    l_param: Lparam,
    time: u32,
    pt: Point,
    l_private: u32,
}

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, Wparam, Lparam) -> Lresult>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: Hinstance,
    h_icon: isize,
    h_cursor: isize,
    hbr_background: Hbrush,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[repr(C)]
struct TriVertex {
    x: i32,
    y: i32,
    red: u16,
    green: u16,
    blue: u16,
    alpha: u16,
}

#[repr(C)]
struct GradientRect {
    upper_left: u32,
    lower_right: u32,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(wc: *const WndClassW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: Hwnd,
        menu: isize,
        instance: Hinstance,
        param: *mut core::ffi::c_void,
    ) -> Hwnd;
    fn DefWindowProcW(hwnd: Hwnd, msg: u32, wp: Wparam, lp: Lparam) -> Lresult;
    fn ShowWindow(hwnd: Hwnd, cmd: i32) -> i32;
    fn UpdateWindow(hwnd: Hwnd) -> i32;
    fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> Lresult;
    fn PostQuitMessage(code: i32);
    fn BeginPaint(hwnd: Hwnd, ps: *mut PaintStruct) -> Hdc;
    fn EndPaint(hwnd: Hwnd, ps: *const PaintStruct) -> i32;
    fn GetClientRect(hwnd: Hwnd, r: *mut Rect) -> i32;
    fn InvalidateRect(hwnd: Hwnd, r: *const Rect, erase: i32) -> i32;
    fn DrawTextW(hdc: Hdc, s: *const u16, len: i32, r: *mut Rect, flags: u32) -> i32;
    fn FillRect(hdc: Hdc, r: *const Rect, br: Hbrush) -> i32;
    fn SetWindowTextW(hwnd: Hwnd, s: *const u16) -> i32;
    fn SetTimer(hwnd: Hwnd, id: usize, ms: u32, cb: *const core::ffi::c_void) -> usize;
    fn KillTimer(hwnd: Hwnd, id: usize) -> i32;
    fn PostMessageW(hwnd: Hwnd, msg: u32, wp: Wparam, lp: Lparam) -> i32;
    fn LoadCursorW(instance: Hinstance, name: *const u16) -> isize;
    fn SetFocus(hwnd: Hwnd) -> Hwnd;
    fn CreateMenu() -> Hmenu;
    fn CreatePopupMenu() -> Hmenu;
    fn AppendMenuW(hmenu: Hmenu, flags: u32, id: usize, item: *const u16) -> i32;
    fn SetMenu(hwnd: Hwnd, hmenu: Hmenu) -> i32;
    fn MessageBoxW(hwnd: Hwnd, text: *const u16, caption: *const u16, flags: u32) -> i32;
    fn GetKeyState(key: i32) -> i16;
    fn GetSystemMetrics(index: i32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateSolidBrush(color: u32) -> Hbrush;
    fn DeleteObject(obj: isize) -> i32;
    fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
    fn CreateCompatibleBitmap(hdc: Hdc, w: i32, h: i32) -> Hbitmap;
    fn SelectObject(hdc: Hdc, obj: isize) -> isize;
    fn BitBlt(dst: Hdc, x: i32, y: i32, w: i32, h: i32, src: Hdc, sx: i32, sy: i32, rop: u32) -> i32;
    fn SetTextColor(hdc: Hdc, color: u32) -> u32;
    fn SetBkMode(hdc: Hdc, mode: i32) -> i32;
    fn CreateFontW(
        h: i32,
        w: i32,
        esc: i32,
        orient: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike: u32,
        charset: u32,
        out_prec: u32,
        clip_prec: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> Hfont;
    fn DeleteDC(hdc: Hdc) -> i32;
    fn CreateRoundRectRgn(l: i32, t: i32, r: i32, b: i32, w: i32, h: i32) -> Hrgn;
    fn FillRgn(hdc: Hdc, rgn: Hrgn, br: Hbrush) -> i32;
    fn FrameRgn(hdc: Hdc, rgn: Hrgn, br: Hbrush, w: i32, h: i32) -> i32;
    fn RoundRect(hdc: Hdc, l: i32, t: i32, r: i32, b: i32, w: i32, h: i32) -> i32;
}

#[link(name = "msimg32")]
extern "system" {
    fn GradientFill(
        hdc: Hdc,
        vertex: *mut TriVertex,
        num_vertex: u32,
        mesh: *mut GradientRect,
        num_mesh: u32,
        mode: u32,
    ) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: Hwnd,
        op: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Hinstance;
}

// ---------------- 常量 ----------------
const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const SW_SHOW: i32 = 5;
const WM_DESTROY: u32 = 0x0002;
const WM_SIZE: u32 = 0x0005;
const WM_PAINT: u32 = 0x000F;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_KEYDOWN: u32 = 0x0100;
const WM_TIMER: u32 = 0x0113;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_COMMAND: u32 = 0x0111;
const WM_APP_DONE: u32 = 0x8001;
const DT_LEFT: u32 = 0x0000;
const DT_TOP: u32 = 0x0000;
const DT_CENTER: u32 = 0x0001;
const DT_RIGHT: u32 = 0x0002;
const DT_VCENTER: u32 = 0x0004;
const DT_SINGLELINE: u32 = 0x0020;
const DT_WORDBREAK: u32 = 0x0010;
const DT_NOPREFIX: u32 = 0x0800;
const DT_END_ELLIPSIS: u32 = 0x8000;
const SRCCOPY: u32 = 0x00CC_0020;
const TRANSPARENT: i32 = 1;
const MF_STRING: u32 = 0;
const MF_POPUP: u32 = 0x10;
const MF_SEPARATOR: u32 = 0x800;

const CMD_OPEN: usize = 1001;
const CMD_REFRESH: usize = 1002;
const CMD_BACK: usize = 1003;
const CMD_ABOUT: usize = 1004;
const CMD_EXIT: usize = 1099;
const CMD_PANEL: usize = 1005;

// ---------------- 配色 ----------------
fn rgb(r: u8, g: u8, b: u8) -> u32 {
    ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

fn hsv(h: f64, s: f64, v: f64) -> u32 {
    let c = v * s;
    let hp = (h % 360.0) / 60.0;
    let x = c * (1.0 - ((hp % 2.0) - 1.0).abs());
    let (r1, g1, b1) = match hp as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    rgb(
        ((r1 + m) * 255.0).clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).clamp(0.0, 255.0) as u8,
    )
}

const APP_BG: u32 = 0x00F3_F1EE; // 主背景（暖白）
const BAR_BG: u32 = 0x00FB_FAF8;
const BAR_LINE: u32 = 0x00DD_D8D2;
const CANVAS_BG: u32 = 0x00EA_E7E2;
const PANEL_BG: u32 = 0x00F8_F7F5;
const PANEL_LINE: u32 = 0x00E0_DBD4;
const TEXT_1: u32 = 0x0024_211D;
const TEXT_2: u32 = 0x0060_5951;
const TEXT_3: u32 = 0x0092_8A80;
const ACCENT: u32 = 0x00C0_7A24; // 深一点的蓝（BGR: 24,7A,C0）
const ACCENT_SOFT: u32 = 0x00F0_E4D8;
const WHITE: u32 = 0x00FF_FFFF;
const TOOLTIP_BG: u32 = 0x00F2_FFF7;
const TOOLTIP_LINE: u32 = 0x00A0_9A90;
const BTN_BG: u32 = 0x00FF_FFFE;
const BTN_HOT: u32 = 0x00EE_F3F8;
const BTN_LINE: u32 = 0x00D4_CFC8;

const TOOLBAR_H: i32 = 48;
const STATUS_H: i32 = 28;
const PANEL_W: i32 = 288;
const GRAD_V: u32 = 1; // GRADIENT_FILL_RECT_V

// ---------------- 应用状态 ----------------
#[derive(Clone, Copy)]
struct Tre {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

struct App {
    hwnd: Hwnd,
    ctr: Arc<Counters>,
    scan: Option<ScanResult>,
    stack: Vec<u32>,
    rects: Vec<(Tre, u32)>,
    drawn: Vec<(Tre, u32)>,
    hover: Option<u32>,
    selected: Option<u32>,
    btn_hot: Option<usize>,
    mouse: Point,
    started: Instant,
    tick: i32,
    loading: bool,
    show_panel: bool,
    crumbs: Vec<(Rect, usize)>,
    rows: Vec<(Rect, u32)>,
    panel_btn: Rect,
    font_ui: Hfont,
    font_bold: Hfont,
    font_block: Hfont,
    font_tiny: Hfont,
    font_title: Hfont,
    cw: i32,
    ch: i32,
    scan_path: String,
}

static APP: OnceLock<Mutex<App>> = OnceLock::new();
static SLOT: OnceLock<Mutex<Option<ScanResult>>> = OnceLock::new();

fn wstr(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

// 工具栏按钮：(命令, 文字, 左, 宽)
const BUTTONS: [(usize, &str, i32, i32); 3] = [
    (CMD_BACK, "←  返回", 12, 76),
    (CMD_REFRESH, "⟳  刷新", 94, 76),
    (CMD_OPEN, "＋  打开", 176, 76),
];
const BTN_Y: i32 = 7;
const BTN_H: i32 = 34;

// ---------------- treemap 布局 ----------------
fn worst(row: &[(u32, f64)], scale: f64, side: f64) -> f64 {
    let mut sum = 0.0;
    let mut mx: f64 = 0.0;
    let mut mn = f64::INFINITY;
    for (_, sz) in row {
        let a = sz * scale;
        sum += a;
        if a > mx {
            mx = a;
        }
        if a < mn {
            mn = a;
        }
    }
    if sum <= 0.0 || mn <= 0.0 || side <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = sum * sum;
    let side2 = side * side;
    (side2 * mx / s2).max(s2 / (side2 * mn))
}

fn layout_row(
    row: &[(u32, f64)],
    scale: f64,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) -> (Vec<(Tre, u32)>, f64, f64, f64, f64) {
    let sum: f64 = row.iter().map(|(_, s)| s * scale).sum();
    let mut out = Vec::new();
    if w >= h {
        let cw = if h > 0.0 { sum / h } else { 0.0 };
        let mut oy = y;
        for &(idx, sz) in row {
            let ch = if cw > 0.0 { sz * scale / cw } else { 0.0 };
            out.push((Tre { x, y: oy, w: cw, h: ch }, idx));
            oy += ch;
        }
        (out, x + cw, y, w - cw, h)
    } else {
        let chh = if w > 0.0 { sum / w } else { 0.0 };
        let mut ox = x;
        for &(idx, sz) in row {
            let cw = if chh > 0.0 { sz * scale / chh } else { 0.0 };
            out.push((Tre { x: ox, y, w: cw, h: chh }, idx));
            ox += cw;
        }
        (out, x, y + chh, w, h - chh)
    }
}

fn squarify(items: &[(u32, f64)], x: f64, y: f64, w: f64, h: f64) -> Vec<(Tre, u32)> {
    let total: f64 = items.iter().map(|(_, s)| *s).sum();
    if total <= 0.0 || w <= 1.0 || h <= 1.0 {
        return Vec::new();
    }
    let scale = (w * h) / total;
    let mut out: Vec<(Tre, u32)> = Vec::new();
    let mut row: Vec<(u32, f64)> = Vec::new();
    let (mut rx, mut ry, mut rw, mut rh) = (x, y, w, h);
    let mut i = 0;
    while i < items.len() {
        let it = items[i];
        let side = rw.min(rh);
        if row.is_empty() {
            row.push(it);
            i += 1;
            continue;
        }
        let cur = worst(&row, scale, side);
        let mut probe = row.clone();
        probe.push(it);
        let nxt = worst(&probe, scale, side);
        if nxt <= cur && row.len() < 40 {
            row.push(it);
            i += 1;
        } else {
            let (rs, nx, ny, nw, nh) = layout_row(&row, scale, rx, ry, rw, rh);
            out.extend(rs);
            rx = nx;
            ry = ny;
            rw = nw;
            rh = nh;
            row.clear();
        }
    }
    if !row.is_empty() {
        let (rs, _, _, _, _) = layout_row(&row, scale, rx, ry, rw, rh);
        out.extend(rs);
    }
    out
}

// ---------------- 绘制原语 ----------------
unsafe fn fill(hdc: Hdc, r: Rect, color: u32) {
    if r.w() <= 0 || r.h() <= 0 {
        return;
    }
    let br = CreateSolidBrush(color);
    FillRect(hdc, &r, br);
    DeleteObject(br);
}

unsafe fn vgrad(hdc: Hdc, r: Rect, top: u32, bottom: u32) {
    if r.w() <= 0 || r.h() <= 0 {
        return;
    }
    let mut v = [
        TriVertex {
            x: r.left,
            y: r.top,
            red: ((top & 0xFF) as u16) << 8,
            green: (((top >> 8) & 0xFF) as u16) << 8,
            blue: (((top >> 16) & 0xFF) as u16) << 8,
            alpha: 0,
        },
        TriVertex {
            x: r.right,
            y: r.bottom,
            red: ((bottom & 0xFF) as u16) << 8,
            green: (((bottom >> 8) & 0xFF) as u16) << 8,
            blue: (((bottom >> 16) & 0xFF) as u16) << 8,
            alpha: 0,
        },
    ];
    let mut g = [GradientRect {
        upper_left: 0,
        lower_right: 1,
    }];
    GradientFill(hdc, v.as_mut_ptr(), 2, g.as_mut_ptr(), 1, GRAD_V);
}

unsafe fn round_fill(hdc: Hdc, r: Rect, radius: i32, color: u32) {
    if r.w() <= 0 || r.h() <= 0 {
        return;
    }
    let rgn = CreateRoundRectRgn(r.left, r.top, r.right + 1, r.bottom + 1, radius * 2, radius * 2);
    let br = CreateSolidBrush(color);
    FillRgn(hdc, rgn, br);
    DeleteObject(br);
    DeleteObject(rgn);
}

unsafe fn round_frame(hdc: Hdc, r: Rect, radius: i32, color: u32) {
    if r.w() <= 0 || r.h() <= 0 {
        return;
    }
    let rgn = CreateRoundRectRgn(r.left, r.top, r.right + 1, r.bottom + 1, radius * 2, radius * 2);
    let br = CreateSolidBrush(color);
    FrameRgn(hdc, rgn, br, 1, 1);
    DeleteObject(br);
    DeleteObject(rgn);
}

unsafe fn text(hdc: Hdc, s: &str, r: Rect, color: u32, flags: u32) {
    if r.w() <= 0 || r.h() <= 0 {
        return;
    }
    let mut rr = r;
    let w = wstr(s);
    SetTextColor(hdc, color);
    SetBkMode(hdc, TRANSPARENT);
    DrawTextW(hdc, w.as_ptr(), -1, &mut rr, flags);
}

unsafe fn hline(hdc: Hdc, x1: i32, x2: i32, y: i32, color: u32) {
    fill(
        hdc,
        Rect {
            left: x1,
            top: y,
            right: x2,
            bottom: y + 1,
        },
        color,
    );
}

// ---------------- 布局 ----------------
fn blocks_area(app: &App) -> Rect {
    Rect {
        left: 0,
        top: TOOLBAR_H,
        right: app.cw - if app.show_panel { PANEL_W } else { 0 },
        bottom: app.ch - STATUS_H,
    }
}

fn relayout(app: &mut App) {
    app.rects.clear();
    app.drawn.clear();
    let area = blocks_area(app);
    let scan = match &app.scan {
        Some(s) => s,
        None => return,
    };
    let idx = *app.stack.last().unwrap_or(&0) as usize;
    let mut items: Vec<(u32, f64)> = Vec::new();
    for &c in &scan.children[idx] {
        let sz = scan.nodes[c as usize].disk;
        if sz > 0 {
            items.push((c, sz as f64));
        }
    }
    app.rects = squarify(
        &items,
        area.left as f64,
        area.top as f64,
        area.w() as f64,
        area.h() as f64,
    );
}

fn current_path(app: &App) -> String {
    let scan = match &app.scan {
        Some(s) => s,
        None => return app.scan_path.clone(),
    };
    let mut p = scan.root.clone();
    for &n in app.stack.iter().skip(1) {
        p.push('\\');
        p.push_str(&scan.nodes[n as usize].name);
    }
    p
}

// ---------------- 工具栏 ----------------
fn draw_toolbar(hdc: Hdc, app: &mut App) {
    unsafe {
        vgrad(
            hdc,
            Rect {
                left: 0,
                top: 0,
                right: app.cw,
                bottom: TOOLBAR_H,
            },
            rgb(252, 251, 249),
            rgb(244, 242, 239),
        );
        hline(hdc, 0, app.cw, TOOLBAR_H - 1, BAR_LINE);

        for (i, (_, glyph, bx, bw)) in BUTTONS.iter().enumerate() {
            let r = Rect {
                left: *bx,
                top: BTN_Y,
                right: bx + bw,
                bottom: BTN_Y + BTN_H,
            };
            let hot = app.btn_hot == Some(i);
            round_fill(hdc, r, 7, if hot { BTN_HOT } else { BTN_BG });
            round_frame(hdc, r, 7, if hot { ACCENT } else { BTN_LINE });
            SelectObject(hdc, app.font_ui);
            text(
                hdc,
                glyph,
                r,
                if hot { ACCENT } else { TEXT_2 },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
        hline(hdc, 264, 264, BTN_Y + 4, BAR_LINE);

        // 可点击面包屑
        app.crumbs.clear();
        let mut x = 278;
        let segs: Vec<String> = {
            let mut v = Vec::new();
            if let Some(s) = &app.scan {
                let root_name = s.root.clone();
                v.push(root_name);
                for &n in app.stack.iter().skip(1) {
                    v.push(s.nodes[n as usize].name.clone());
                }
            } else {
                v.push(app.scan_path.clone());
            }
            v
        };
        SelectObject(hdc, app.font_ui);
        for (i, seg) in segs.iter().enumerate() {
            if i > 0 {
                text(
                    hdc,
                    "›",
                    Rect {
                        left: x,
                        top: 0,
                        right: x + 14,
                        bottom: TOOLBAR_H,
                    },
                    TEXT_3,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                x += 14;
            }
            let approx = seg.chars().count() as i32 * 8 + 14;
            let limit = app.cw - 24;
            let seg_r = Rect {
                left: x,
                top: 6,
                right: (x + approx).min(limit),
                bottom: TOOLBAR_H - 6,
            };
            let is_last = i == segs.len() - 1;
            if is_last {
                round_fill(hdc, seg_r, 6, ACCENT_SOFT);
            }
            text(
                hdc,
                seg,
                Rect {
                    left: seg_r.left + 7,
                    top: seg_r.top,
                    right: seg_r.right - 7,
                    bottom: seg_r.bottom,
                },
                if is_last { TEXT_1 } else { TEXT_2 },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            app.crumbs.push((seg_r, i));
            x = seg_r.right + 2;
            if x > limit {
                break;
            }
        }
    }
}

// ---------------- treemap ----------------
struct Ctx<'a> {
    hdc: Hdc,
    scan: &'a ScanResult,
    hover: Option<u32>,
    selected: Option<u32>,
    font_block: Hfont,
    font_tiny: Hfont,
    drawn: Vec<(Tre, u32)>,
}

fn block_of(ctx: &mut Ctx, idx: u32, r: Tre, depth: u32, view_total: u64) {
    if r.w < 2.0 || r.h < 2.0 {
        return;
    }
    let node = &ctx.scan.nodes[idx as usize];
    let hue = (idx as f64 * 23.7) % 360.0;
    let (s, v) = match depth {
        0 => (0.34, 0.95),
        1 => (0.24, 0.96),
        _ => (0.16, 0.98),
    };
    let body_top = hsv(hue, s, v);
    let body_bot = hsv(hue, s, (v - 0.05).max(0.0));
    let head_top = hsv(hue, s, (v - 0.10).max(0.0));
    let head_bot = hsv(hue, s, (v - 0.15).max(0.0));

    let rr = Rect {
        left: r.x as i32,
        top: r.y as i32,
        right: (r.x + r.w) as i32,
        bottom: (r.y + r.h) as i32,
    };
    unsafe {
        vgrad(ctx.hdc, rr, body_top, body_bot);
    }
    ctx.drawn.push((r, idx));

    let has_label = match depth {
        0 => r.w > 60.0 && r.h > 18.0,
        1 => r.w > 74.0 && r.h > 22.0,
        _ => r.w > 120.0 && r.h > 28.0,
    };
    let label_h = if has_label {
        if depth == 0 {
            20.0
        } else {
            17.0
        }
    } else {
        0.0
    };

    if has_label {
        unsafe {
            vgrad(
                ctx.hdc,
                Rect {
                    left: rr.left,
                    top: rr.top,
                    right: rr.right,
                    bottom: rr.top + label_h as i32,
                },
                head_top,
                head_bot,
            );
        }
    }

    if node.is_dir && depth < 3 {
        let ch = &ctx.scan.children[idx as usize];
        if !ch.is_empty() && r.w > 50.0 && r.h > 52.0 {
            let inner = Tre {
                x: r.x + 3.0,
                y: r.y + label_h + 4.0,
                w: r.w - 6.0,
                h: r.h - label_h - 6.0,
            };
            if inner.w > 12.0 && inner.h > 12.0 {
                let mut items: Vec<(u32, f64)> = Vec::new();
                for &c in ch {
                    let sz = ctx.scan.nodes[c as usize].disk;
                    if sz > 0 {
                        items.push((c, sz as f64));
                    }
                }
                let rects = squarify(&items, inner.x, inner.y, inner.w, inner.h);
                for (cr, ci) in rects {
                    block_of(ctx, ci, cr, depth + 1, view_total);
                }
            }
        }
    }

    unsafe {
        // 1px 白色分隔，做出卡片感
        hline(ctx.hdc, rr.left, rr.right, rr.top, rgb(255, 255, 255));
        hline(ctx.hdc, rr.left, rr.right, rr.bottom - 1, rgb(255, 255, 255));
        fill(
            ctx.hdc,
            Rect {
                left: rr.left,
                top: rr.top,
                right: rr.left + 1,
                bottom: rr.bottom,
            },
            rgb(255, 255, 255),
        );
        fill(
            ctx.hdc,
            Rect {
                left: rr.right - 1,
                top: rr.top,
                right: rr.right,
                bottom: rr.bottom,
            },
            rgb(255, 255, 255),
        );

        if has_label {
            let size_txt = fmt_size(node.disk);
            let reserve = if r.w > 130.0 { 62 } else { 0 };
            SelectObject(ctx.hdc, ctx.font_block);
            text(
                ctx.hdc,
                &node.name,
                Rect {
                    left: rr.left + 6,
                    top: rr.top + 1,
                    right: rr.right - 6 - reserve,
                    bottom: rr.top + label_h as i32,
                },
                TEXT_1,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            if reserve > 0 {
                SelectObject(ctx.hdc, ctx.font_tiny);
                text(
                    ctx.hdc,
                    &size_txt,
                    Rect {
                        left: rr.right - 6 - reserve,
                        top: rr.top + 1,
                        right: rr.right - 6,
                        bottom: rr.top + label_h as i32,
                    },
                    TEXT_2,
                    DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
            let _ = view_total;
        }

        if ctx.hover == Some(idx) {
            round_frame(ctx.hdc, rr, 0, ACCENT);
            round_frame(
                ctx.hdc,
                Rect {
                    left: rr.left + 1,
                    top: rr.top + 1,
                    right: rr.right - 1,
                    bottom: rr.bottom - 1,
                },
                0,
                ACCENT,
            );
        }
        if ctx.selected == Some(idx) {
            for i in 0..2 {
                round_frame(
                    ctx.hdc,
                    Rect {
                        left: rr.left + i,
                        top: rr.top + i,
                        right: rr.right - i,
                        bottom: rr.bottom - i,
                    },
                    0,
                    ACCENT,
                );
            }
        }
    }
}

fn draw_canvas(hdc: Hdc, app: &mut App) {
    let area = blocks_area(app);
    unsafe {
        fill(hdc, area, CANVAS_BG);
    }
    if app.scan.is_none() {
        draw_progress(hdc, app);
        return;
    }
    let (font_block, font_tiny, hover, selected, rects) = (
        app.font_block,
        app.font_tiny,
        app.hover,
        app.selected,
        app.rects.clone(),
    );
    let mut ctx;
    {
        let scan = app.scan.as_ref().unwrap();
        let cur = *app.stack.last().unwrap_or(&0);
        let total = scan.nodes[cur as usize].disk.max(1);
        ctx = Ctx {
            hdc,
            scan,
            hover,
            selected,
            font_block,
            font_tiny,
            drawn: Vec::new(),
        };
        for (r, idx) in rects {
            block_of(&mut ctx, idx, r, 0, total);
        }
    }
    app.drawn = std::mem::take(&mut ctx.drawn);
    draw_tooltip(hdc, app);
}

fn draw_progress(hdc: Hdc, app: &App) {
    let area = blocks_area(app);
    let bw = 460.min(area.w() - 40);
    let bh = 118;
    let bx = area.left + (area.w() - bw) / 2;
    let by = area.top + (area.h() - bh) / 2 - 20;
    let card = Rect {
        left: bx,
        top: by,
        right: bx + bw,
        bottom: by + bh,
    };
    unsafe {
        round_fill(hdc, card, 10, WHITE);
        round_frame(hdc, card, 10, PANEL_LINE);
        SelectObject(hdc, app.font_title);
        text(
            hdc,
            "正在扫描",
            Rect {
                left: card.left + 20,
                top: card.top + 14,
                right: card.right - 20,
                bottom: card.top + 38,
            },
            TEXT_1,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(hdc, app.font_ui);
        text(
            hdc,
            &app.scan_path,
            Rect {
                left: card.left + 20,
                top: card.top + 40,
                right: card.right - 20,
                bottom: card.top + 62,
            },
            TEXT_2,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        let d = app.ctr.dirs.load(Ordering::Relaxed);
        let f = app.ctr.files.load(Ordering::Relaxed);
        text(
            hdc,
            &format!(
                "目录 {}    文件 {}    拒绝访问 {}",
                d,
                f,
                app.ctr.denied.load(Ordering::Relaxed)
            ),
            Rect {
                left: card.left + 20,
                top: card.top + 62,
                right: card.right - 20,
                bottom: card.top + 84,
            },
            TEXT_3,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
        );
        // 无限进度条
        let track = Rect {
            left: card.left + 20,
            top: card.bottom - 26,
            right: card.right - 20,
            bottom: card.bottom - 18,
        };
        round_fill(hdc, track, 4, rgb(232, 229, 224));
        let tw = track.w() as f64;
        let seg = tw * 0.28;
        let pos = (app.tick as f64 * 0.035).fract();
        let sx = track.left + (pos * (tw - seg)) as i32;
        round_fill(
            hdc,
            Rect {
                left: sx,
                top: track.top,
                right: sx + seg as i32,
                bottom: track.bottom,
            },
            4,
            ACCENT,
        );
    }
}

fn draw_tooltip(hdc: Hdc, app: &App) {
    let (idx, scan) = match (app.hover, &app.scan) {
        (Some(i), Some(s)) => (i, s),
        _ => return,
    };
    let node = &scan.nodes[idx as usize];
    let cur = *app.stack.last().unwrap_or(&0);
    let total = scan.nodes[cur as usize].disk.max(1);
    let pct = node.disk as f64 * 100.0 / total as f64;
    let area = blocks_area(app);
    let tw = 400.min(area.w() - 30);
    let th = 74;
    let mut tx = app.mouse.x + 18;
    let mut ty = app.mouse.y + 20;
    if tx + tw > area.right - 6 {
        tx = area.right - tw - 6;
    }
    if ty + th > area.bottom - 6 {
        ty = area.bottom - th - 6;
    }
    let boxr = Rect {
        left: tx,
        top: ty,
        right: tx + tw,
        bottom: ty + th,
    };
    unsafe {
        round_fill(hdc, boxr, 8, TOOLTIP_BG);
        round_frame(hdc, boxr, 8, TOOLTIP_LINE);
        SelectObject(hdc, app.font_bold);
        text(
            hdc,
            &node.name,
            Rect {
                left: tx + 10,
                top: ty + 7,
                right: tx + tw - 10,
                bottom: ty + 27,
            },
            TEXT_1,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(hdc, app.font_ui);
        text(
            hdc,
            &format!(
                "{}    占本层 {:.2}%    {}",
                fmt_size(node.disk),
                pct,
                if node.is_dir { "目录" } else { "文件" }
            ),
            Rect {
                left: tx + 10,
                top: ty + 28,
                right: tx + tw - 10,
                bottom: ty + 48,
            },
            TEXT_2,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(hdc, app.font_tiny);
        text(
            hdc,
            "左键进入 / 右键返回",
            Rect {
                left: tx + 10,
                top: ty + 50,
                right: tx + tw - 10,
                bottom: ty + 68,
            },
            TEXT_3,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
        );
    }
}

// ---------------- 右侧详情 ----------------
fn draw_panel(hdc: Hdc, app: &mut App) {
    if !app.show_panel {
        return;
    }
    let panel = Rect {
        left: app.cw - PANEL_W,
        top: TOOLBAR_H,
        right: app.cw,
        bottom: app.ch - STATUS_H,
    };
    app.rows.clear();
    app.panel_btn = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe {
        fill(hdc, panel, PANEL_BG);
        fill(
            hdc,
            Rect {
                left: panel.left,
                top: panel.top,
                right: panel.left + 1,
                bottom: panel.bottom,
            },
            PANEL_LINE,
        );
        SelectObject(hdc, app.font_title);
        text(
            hdc,
            "详情",
            Rect {
                left: panel.left + 16,
                top: panel.top + 12,
                right: panel.right - 16,
                bottom: panel.top + 36,
            },
            TEXT_1,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
        );

        let scan = match &app.scan {
            Some(s) => s,
            None => return,
        };
        let sel = app.selected.unwrap_or(*app.stack.last().unwrap_or(&0));
        let node = &scan.nodes[sel as usize];
        let cur = *app.stack.last().unwrap_or(&0);
        let total = scan.nodes[cur as usize].disk.max(1);
        let pct = node.disk as f64 * 100.0 / total as f64;
        let mut y = panel.top + 44;
        SelectObject(hdc, app.font_bold);
        text(
            hdc,
            &node.name,
            Rect {
                left: panel.left + 16,
                top: y,
                right: panel.right - 16,
                bottom: y + 22,
            },
            TEXT_1,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        y += 24;
        SelectObject(hdc, app.font_ui);
        text(
            hdc,
            &format!("{}    占本层 {:.2}%", fmt_size(node.disk), pct),
            Rect {
                left: panel.left + 16,
                top: y,
                right: panel.right - 16,
                bottom: y + 20,
            },
            TEXT_2,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
        );
        y += 20;
        let kids = &scan.children[sel as usize];
        let sub_dirs = kids
            .iter()
            .filter(|k| scan.nodes[**k as usize].is_dir)
            .count();
        text(
            hdc,
            &format!(
                "逻辑 {}    子项 {} 个（目录 {}）",
                fmt_size(node.logical),
                kids.len(),
                sub_dirs
            ),
            Rect {
                left: panel.left + 16,
                top: y,
                right: panel.right - 16,
                bottom: y + 20,
            },
            TEXT_3,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        y += 26;

        // 完整路径
        SelectObject(hdc, app.font_tiny);
        let full = {
            let mut parts: Vec<String> = Vec::new();
            let mut cur_idx = sel;
            loop {
                parts.push(scan.nodes[cur_idx as usize].name.clone());
                let p = scan.nodes[cur_idx as usize].parent;
                if p == u32::MAX {
                    break;
                }
                cur_idx = p;
            }
            parts.reverse();
            parts.join("\\")
        };
        text(
            hdc,
            &full,
            Rect {
                left: panel.left + 16,
                top: y,
                right: panel.right - 16,
                bottom: y + 42,
            },
            TEXT_3,
            DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        y += 48;
        hline(hdc, panel.left + 16, panel.right - 16, y, PANEL_LINE);
        y += 12;

        // 「打开位置」按钮
        let btn = Rect {
            left: panel.left + 16,
            top: y,
            right: panel.left + 16 + 168,
            bottom: y + 30,
        };
        round_fill(hdc, btn, 7, ACCENT_SOFT);
        round_frame(hdc, btn, 7, ACCENT);
        SelectObject(hdc, app.font_ui);
        text(
            hdc,
            "在资源管理器中打开",
            btn,
            ACCENT,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        app.panel_btn = btn;
        y += 44;

        // 本层 Top 列表
        hline(hdc, panel.left + 16, panel.right - 16, y, PANEL_LINE);
        y += 12;
        SelectObject(hdc, app.font_bold);
        text(
            hdc,
            "本层占用排行",
            Rect {
                left: panel.left + 16,
                top: y,
                right: panel.right - 16,
                bottom: y + 20,
            },
            TEXT_1,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
        );
        y += 26;
        let row_h = 26;
        for &c in kids.iter().take(12) {
            if y + row_h > panel.bottom - 8 {
                break;
            }
            let cn = &scan.nodes[c as usize];
            let row = Rect {
                left: panel.left + 8,
                top: y,
                right: panel.right - 8,
                bottom: y + row_h - 2,
            };
            if app.hover == Some(c) {
                round_fill(hdc, row, 6, ACCENT_SOFT);
            }
            SelectObject(hdc, app.font_ui);
            text(
                hdc,
                &cn.name,
                Rect {
                    left: row.left + 8,
                    top: row.top,
                    right: row.right - 76,
                    bottom: row.bottom,
                },
                TEXT_1,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(hdc, app.font_tiny);
            text(
                hdc,
                &fmt_size(cn.disk),
                Rect {
                    left: row.right - 76,
                    top: row.top,
                    right: row.right - 8,
                    bottom: row.bottom,
                },
                TEXT_2,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            app.rows.push((row, c));
            y += row_h;
        }
    }
}

// ---------------- 状态栏 ----------------
fn draw_status(hdc: Hdc, app: &App) {
    unsafe {
        let bar = Rect {
            left: 0,
            top: app.ch - STATUS_H,
            right: app.cw,
            bottom: app.ch,
        };
        vgrad(hdc, bar, rgb(247, 245, 242), rgb(240, 238, 234));
        hline(hdc, 0, app.cw, bar.top, BAR_LINE);
        SelectObject(hdc, app.font_tiny);
        let left = match &app.scan {
            Some(scan) => {
                let idx = *app.stack.last().unwrap_or(&0) as usize;
                let node = &scan.nodes[idx];
                let pct = node.disk as f64 * 100.0 / scan.total.max(1) as f64;
                format!(
                    "当前 {}  ({:.2}%)      整盘 {}",
                    fmt_size(node.disk),
                    pct,
                    fmt_size(scan.total)
                )
            }
            None => format!("正在扫描 {} …", app.scan_path),
        };
        text(
            hdc,
            &left,
            Rect {
                left: 12,
                top: bar.top,
                right: app.cw / 2,
                bottom: bar.bottom,
            },
            TEXT_2,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        let right = match &app.scan {
            Some(scan) => format!(
                "文件 {}   目录 {}   拒绝 {}   {:.1}s",
                scan.files, scan.dirs, scan.denied, scan.secs
            ),
            None => String::new(),
        };
        text(
            hdc,
            &right,
            Rect {
                left: app.cw / 2,
                top: bar.top,
                right: app.cw - 12,
                bottom: bar.bottom,
            },
            TEXT_3,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }
}

fn draw(app: &mut App, hdc: Hdc) {
    draw_toolbar(hdc, app);
    draw_canvas(hdc, app);
    draw_panel(hdc, app);
    draw_status(hdc, app);
}

// ---------------- 命中测试 ----------------
fn hit_block(app: &App, x: i32, y: i32) -> Option<u32> {
    let xf = x as f64;
    let yf = y as f64;
    for (r, idx) in app.drawn.iter().rev() {
        if xf >= r.x && xf < r.x + r.w && yf >= r.y && yf < r.y + r.h {
            return Some(*idx);
        }
    }
    None
}

fn hit_button(x: i32, y: i32) -> Option<usize> {
    for (i, (_, _, bx, bw)) in BUTTONS.iter().enumerate() {
        if x >= *bx && x < bx + bw && y >= BTN_Y && y < BTN_Y + BTN_H {
            return Some(i);
        }
    }
    None
}

fn hit_crumb(app: &App, x: i32, y: i32) -> Option<usize> {
    for (r, i) in &app.crumbs {
        if r.has(x, y) {
            return Some(*i);
        }
    }
    None
}

fn hit_row(app: &App, x: i32, y: i32) -> Option<u32> {
    for (r, idx) in &app.rows {
        if r.has(x, y) {
            return Some(*idx);
        }
    }
    None
}

// ---------------- 动作 ----------------
fn start_scan(hwnd: Hwnd, path: String) {
    let ctr;
    {
        let mut app = match APP.get().unwrap().lock() {
            Ok(a) => a,
            Err(_) => return,
        };
        app.scan = None;
        app.stack = vec![0];
        app.rects.clear();
        app.drawn.clear();
        app.hover = None;
        app.selected = None;
        app.loading = true;
        app.started = Instant::now();
        app.scan_path = path.clone();
        app.ctr.dirs.store(0, Ordering::Relaxed);
        app.ctr.files.store(0, Ordering::Relaxed);
        app.ctr.denied.store(0, Ordering::Relaxed);
        app.ctr.locked.store(0, Ordering::Relaxed);
        app.ctr.reparse.store(0, Ordering::Relaxed);
        ctr = app.ctr.clone();
    }
    if let Some(slot) = SLOT.get() {
        *slot.lock().unwrap() = None;
    }
    unsafe {
        SetTimer(hwnd, 1, 60, std::ptr::null());
    }
    std::thread::spawn(move || {
        let threads = std::thread::available_parallelism()
            .map(|v| v.get())
            .unwrap_or(4);
        let res = run_scan(&path, threads, ctr);
        if let Some(slot) = SLOT.get() {
            *slot.lock().unwrap() = Some(res);
        }
        unsafe {
            PostMessageW(hwnd, WM_APP_DONE, 0, 0);
        }
    });
}

fn drill_to(app: &mut App, idx: u32) {
    let nodes = match &app.scan {
        Some(s) => &s.nodes,
        None => return,
    };
    let mut chain = Vec::new();
    let mut cur = idx;
    loop {
        chain.push(cur);
        let p = nodes[cur as usize].parent;
        if p == u32::MAX {
            break;
        }
        cur = p;
    }
    chain.reverse();
    app.stack = chain;
    app.hover = None;
    app.selected = None;
    relayout(app);
}

fn open_in_explorer(app: &App) {
    let scan = match &app.scan {
        Some(s) => s,
        None => return,
    };
    let idx = app.selected.unwrap_or(*app.stack.last().unwrap_or(&0));
    let node = &scan.nodes[idx as usize];
    // 拼完整路径
    let mut parts: Vec<String> = Vec::new();
    let mut cur = idx;
    loop {
        parts.push(scan.nodes[cur as usize].name.clone());
        let p = scan.nodes[cur as usize].parent;
        if p == u32::MAX {
            break;
        }
        cur = p;
    }
    parts.reverse();
    let full = parts.join("\\");
    unsafe {
        if node.is_dir {
            ShellExecuteW(
                0,
                wstr("open").as_ptr(),
                wstr("explorer").as_ptr(),
                wstr(&full).as_ptr(),
                std::ptr::null(),
                1,
            );
        } else {
            let arg = format!("/select,\"{}\"", full);
            ShellExecuteW(
                0,
                wstr("open").as_ptr(),
                wstr("explorer").as_ptr(),
                wstr(&arg).as_ptr(),
                std::ptr::null(),
                1,
            );
        }
    }
}

fn do_command(hwnd: Hwnd, cmd: usize) {
    match cmd {
        CMD_OPEN => {
            if let Some(p) = unsafe { pick_folder(hwnd) } {
                start_scan(hwnd, p);
            }
        }
        CMD_REFRESH => {
            let p = match APP.get().unwrap().lock() {
                Ok(a) => a.scan_path.clone(),
                Err(_) => return,
            };
            if !p.is_empty() {
                start_scan(hwnd, p);
            }
        }
        CMD_BACK => {
            if let Ok(mut app) = APP.get().unwrap().lock() {
                if app.stack.len() > 1 {
                    app.stack.pop();
                    app.hover = None;
                    app.selected = None;
                    relayout(&mut app);
                }
            }
            unsafe {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
        CMD_PANEL => {
            if let Ok(mut app) = APP.get().unwrap().lock() {
                app.show_panel = !app.show_panel;
                relayout(&mut app);
            }
            unsafe {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
        CMD_ABOUT => unsafe {
            MessageBoxW(
                hwnd,
                wstr("spacescan 0.3.0\n\nWindows 磁盘占用扫描器\n纯 Rust + Win32，无第三方依赖\n\n左键进入目录 · 右键/Esc 返回 · F5 重扫 · Ctrl+O 换目录").as_ptr(),
                wstr("关于 spacescan").as_ptr(),
                0x40,
            );
        },
        CMD_EXIT => unsafe {
            PostMessageW(hwnd, 0x0010, 0, 0);
        },
        _ => {}
    }
}

unsafe extern "system" fn wnd_proc(hwnd: Hwnd, msg: u32, wp: Wparam, lp: Lparam) -> Lresult {
    match msg {
        WM_PAINT => {
            let mut ps = PaintStruct {
                hdc: 0,
                f_erase: 0,
                rc_paint: Rect {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                f_restore: 0,
                f_inc_update: 0,
                rgb_reserved: [0; 32],
            };
            let hdc = BeginPaint(hwnd, &mut ps);
            let (cw, ch) = {
                let app = APP.get().unwrap().lock().unwrap();
                (app.cw, app.ch)
            };
            let mem = CreateCompatibleDC(hdc);
            let bmp = CreateCompatibleBitmap(hdc, cw.max(1), ch.max(1));
            let old = SelectObject(mem, bmp);
            {
                let mut app = APP.get().unwrap().lock().unwrap();
                draw(&mut app, mem);
            }
            BitBlt(hdc, 0, 0, cw, ch, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old);
            DeleteObject(bmp);
            DeleteDC(mem);
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_SIZE => {
            let w = (lp & 0xFFFF) as i32;
            let h = ((lp >> 16) & 0xFFFF) as i32;
            if let Ok(mut app) = APP.get().unwrap().lock() {
                app.cw = w;
                app.ch = h;
                relayout(&mut app);
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let mut need = false;
            if let Ok(mut app) = APP.get().unwrap().lock() {
                app.mouse = Point { x, y };
                let b = hit_button(x, y);
                if app.btn_hot != b {
                    app.btn_hot = b;
                    need = true;
                }
                let mut h = hit_block(&app, x, y);
                if h.is_none() {
                    if let Some(r) = hit_row(&app, x, y) {
                        h = Some(r);
                    }
                }
                if app.hover != h {
                    app.hover = h;
                    need = true;
                }
            }
            if need {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONUP => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            if let Some(b) = hit_button(x, y) {
                do_command(hwnd, BUTTONS[b].0);
                return 0;
            }
            let mut action = 0; // 0 无 1 重绘 2 扫描
            if let Ok(mut app) = APP.get().unwrap().lock() {
                if let Some(ci) = hit_crumb(&app, x, y) {
                    if ci + 1 < app.stack.len() {
                        app.stack.truncate(ci + 1);
                        app.hover = None;
                        app.selected = None;
                        relayout(&mut app);
                    }
                    action = 1;
                } else if app.panel_btn.has(x, y) {
                    open_in_explorer(&app);
                    action = 1;
                } else if let Some(idx) = hit_block(&app, x, y) {
                    let is_dir = match &app.scan {
                        Some(s) => s.nodes[idx as usize].is_dir,
                        None => false,
                    };
                    app.selected = Some(idx);
                    if is_dir {
                        drill_to(&mut app, idx);
                    }
                    action = 1;
                } else if let Some(idx) = hit_row(&app, x, y) {
                    let is_dir = match &app.scan {
                        Some(s) => s.nodes[idx as usize].is_dir,
                        None => false,
                    };
                    app.selected = Some(idx);
                    if is_dir {
                        drill_to(&mut app, idx);
                    }
                    action = 1;
                }
            }
            let _ = action;
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_RBUTTONUP => {
            do_command(hwnd, CMD_BACK);
            0
        }
        WM_KEYDOWN => {
            let ctrl = GetKeyState(0x11) < 0;
            match wp {
                0x1B | 0x08 => do_command(hwnd, CMD_BACK),
                0x74 => do_command(hwnd, CMD_REFRESH),
                0x4F if ctrl => do_command(hwnd, CMD_OPEN),
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            let id = wp & 0xFFFF;
            do_command(hwnd, id);
            0
        }
        WM_TIMER => {
            let mut loading = false;
            if let Ok(mut app) = APP.get().unwrap().lock() {
                app.tick = app.tick.wrapping_add(1);
                loading = app.loading;
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            let _ = loading;
            0
        }
        WM_APP_DONE => {
            if let Ok(mut app) = APP.get().unwrap().lock() {
                let mut slot = SLOT.get().unwrap().lock().unwrap();
                if let Some(res) = slot.take() {
                    let title = format!("spacescan — {}   ({})", res.root, fmt_size(res.total));
                    SetWindowTextW(hwnd, wstr(&title).as_ptr());
                    app.stack.clear();
                    app.stack.push(0);
                    app.scan = Some(res);
                    app.loading = false;
                }
                relayout(&mut app);
            }
            KillTimer(hwnd, 1);
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn build_menu() -> Hmenu {
    let bar = CreateMenu();
    let file = CreatePopupMenu();
    AppendMenuW(file, MF_STRING, CMD_OPEN, wstr("打开目录…\tCtrl+O").as_ptr());
    AppendMenuW(file, MF_STRING, CMD_REFRESH, wstr("重新扫描\tF5").as_ptr());
    AppendMenuW(file, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(file, MF_STRING, CMD_EXIT, wstr("退出").as_ptr());
    AppendMenuW(bar, MF_POPUP, file as usize, wstr("文件(&F)").as_ptr());

    let view = CreatePopupMenu();
    AppendMenuW(view, MF_STRING, CMD_BACK, wstr("返回上级\tEsc").as_ptr());
    AppendMenuW(view, MF_STRING, CMD_PANEL, wstr("显示/隐藏详情面板").as_ptr());
    AppendMenuW(bar, MF_POPUP, view as usize, wstr("视图(&V)").as_ptr());

    let help = CreatePopupMenu();
    AppendMenuW(help, MF_STRING, CMD_ABOUT, wstr("关于 spacescan").as_ptr());
    AppendMenuW(bar, MF_POPUP, help as usize, wstr("帮助(&H)").as_ptr());
    bar
}

fn main() {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class_name = wstr("SpaceScanWnd");
        let face: Vec<u16> = "Microsoft YaHei UI\0".encode_utf16().collect();
        let mono: Vec<u16> = "Consolas\0".encode_utf16().collect();

        let font_ui = CreateFontW(-14, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
        let font_bold = CreateFontW(-14, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
        let font_block = CreateFontW(-13, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
        let font_tiny = CreateFontW(-12, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, mono.as_ptr());
        let font_title = CreateFontW(-18, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());

        APP.set(Mutex::new(App {
            hwnd: 0,
            ctr: Arc::new(Counters::new()),
            scan: None,
            stack: vec![0],
            rects: Vec::new(),
            drawn: Vec::new(),
            hover: None,
            selected: None,
            btn_hot: None,
            mouse: Point { x: 0, y: 0 },
            started: Instant::now(),
            tick: 0,
            loading: true,
            show_panel: true,
            crumbs: Vec::new(),
            rows: Vec::new(),
            panel_btn: Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            font_ui,
            font_bold,
            font_block,
            font_tiny,
            font_title,
            cw: 1280,
            ch: 820,
            scan_path: String::new(),
        }))
        .ok();
        SLOT.set(Mutex::new(None)).ok();

        let wc = WndClassW {
            style: 0x0003,
            lpfn_wnd_proc: Some(wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: 0,
            h_cursor: LoadCursorW(0, 32512 as *const u16),
            hbr_background: 0,
            lpsz_menu_name: std::ptr::null(),
            lpsz_class_name: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let sw = GetSystemMetrics(0);
        let sh = GetSystemMetrics(1);
        let win_w = (sw - 260).min(1440).max(980);
        let win_h = (sh - 160).min(920).max(640);
        let x = (sw - win_w) / 2;
        let y = (sh - win_h) / 2 - 20;

        let title = wstr("spacescan");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            x,
            y,
            win_w,
            win_h,
            0,
            0,
            hinst,
            std::ptr::null_mut(),
        );
        if hwnd == 0 {
            return;
        }
        SetMenu(hwnd, build_menu());
        {
            if let Ok(mut app) = APP.get().unwrap().lock() {
                app.hwnd = hwnd;
                let mut r = Rect {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                GetClientRect(hwnd, &mut r);
                app.cw = r.right;
                app.ch = r.bottom;
            }
        }
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetFocus(hwnd);

        let target = match std::env::args().nth(1) {
            Some(p) => Some(p),
            None => pick_folder(hwnd),
        };
        match target {
            Some(t) => start_scan(hwnd, t),
            None => PostQuitMessage(0),
        }

        let mut msg = Msg {
            hwnd: 0,
            message: 0,
            w_param: 0,
            l_param: 0,
            time: 0,
            pt: Point { x: 0, y: 0 },
            l_private: 0,
        };
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
