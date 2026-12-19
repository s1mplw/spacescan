#![windows_subsystem = "windows"]
// spacescan GUI：仿 SpaceSniffer 的经典界面（菜单栏 + 工具栏 + 淡彩嵌套 treemap + 状态栏）
// 纯 Win32 + GDI，无第三方依赖
mod scan;

use scan::{fmt_size, pick_folder, run_scan, Counters, ScanResult};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

// ---------------- Win32 基础 ----------------
type Hwnd = isize;
type Hinstance = isize;
type Hdc = isize;
type Hbrush = isize;
type Hfont = isize;
type Hbitmap = isize;
type Hmenu = isize;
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
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Hinstance;
}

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

// ---------------- 配色（浅色，贴近 SpaceSniffer） ----------------
fn rgb(r: u8, g: u8, b: u8) -> u32 {
    ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

fn hsv_color(h: f64, s: f64, v: f64) -> u32 {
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

const CANVAS_BG: u32 = 0x00E9_E5E0;
const BAR_BG: u32 = 0x00F5_F3F0;
const BAR_LINE: u32 = 0x00C8_C3BC;
const BTN_BG: u32 = 0x00FC_FBF9;
const BTN_HOT: u32 = 0x00E2_EDF9;
const BTN_LINE: u32 = 0x00A8_A199;
const TEXT_DARK: u32 = 0x001F_1D1A;
const TEXT_MID: u32 = 0x0052_4D47;
const TEXT_GRAY: u32 = 0x007E_786F;
const WHITE: u32 = 0x00FF_FFFF;
const TOOLTIP_BG: u32 = 0x00E1_FFF0;
const TOOLTIP_LINE: u32 = 0x0075_7470;
const HOT_LINE: u32 = 0x00C8_6E_1E; // 悬停边框（BGR）
const HOT_BLUE: u32 = 0x00CA_7E20;

const TOOLBAR_H: i32 = 42;
const STATUS_H: i32 = 26;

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
    btn_hot: Option<usize>,
    mouse: Point,
    started: Instant,
    loading: bool,
    font: Hfont,
    font_small: Hfont,
    font_bold: Hfont,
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

const BUTTONS: [(usize, &str, i32, i32); 3] = [
    (CMD_BACK, "← 返回", 8, 66),
    (CMD_REFRESH, "⟳ 刷新", 80, 66),
    (CMD_OPEN, "选择目录…", 152, 92),
];
const BTN_Y: i32 = 8;
const BTN_H: i32 = 26;

// ---------------- squarified treemap ----------------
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

// ---------------- 绘制辅助 ----------------
unsafe fn fill(hdc: Hdc, r: Rect, color: u32) {
    if r.right <= r.left || r.bottom <= r.top {
        return;
    }
    let br = CreateSolidBrush(color);
    FillRect(hdc, &r, br);
    DeleteObject(br);
}

unsafe fn text(hdc: Hdc, s: &str, r: Rect, color: u32, flags: u32) {
    if r.right <= r.left || r.bottom <= r.top {
        return;
    }
    let mut rr = r;
    let w = wstr(s);
    SetTextColor(hdc, color);
    SetBkMode(hdc, TRANSPARENT);
    DrawTextW(hdc, w.as_ptr(), -1, &mut rr, flags);
}

unsafe fn frame(hdc: Hdc, r: Rect, color: u32) {
    fill(
        hdc,
        Rect {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.top + 1,
        },
        color,
    );
    fill(
        hdc,
        Rect {
            left: r.left,
            top: r.bottom - 1,
            right: r.right,
            bottom: r.bottom,
        },
        color,
    );
    fill(
        hdc,
        Rect {
            left: r.left,
            top: r.top,
            right: r.left + 1,
            bottom: r.bottom,
        },
        color,
    );
    fill(
        hdc,
        Rect {
            left: r.right - 1,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        },
        color,
    );
}

// ---------------- 布局 ----------------
fn relayout(app: &mut App) {
    app.rects.clear();
    app.drawn.clear();
    let (cw, ch) = (app.cw, app.ch);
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
        0.0,
        TOOLBAR_H as f64,
        cw as f64,
        (ch - TOOLBAR_H - STATUS_H) as f64,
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
fn draw_toolbar(hdc: Hdc, app: &App) {
    unsafe {
        fill(
            hdc,
            Rect {
                left: 0,
                top: 0,
                right: app.cw,
                bottom: TOOLBAR_H,
            },
            BAR_BG,
        );
        fill(
            hdc,
            Rect {
                left: 0,
                top: TOOLBAR_H - 2,
                right: app.cw,
                bottom: TOOLBAR_H,
            },
            BAR_LINE,
        );
        for (i, (_, label, bx, bw)) in BUTTONS.iter().enumerate() {
            let r = Rect {
                left: *bx,
                top: BTN_Y,
                right: bx + bw,
                bottom: BTN_Y + BTN_H,
            };
            fill(hdc, r, if app.btn_hot == Some(i) { BTN_HOT } else { BTN_BG });
            frame(hdc, r, BTN_LINE);
            SelectObject(hdc, app.font);
            text(
                hdc,
                label,
                r,
                TEXT_DARK,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_CENTER,
            );
        }
        SelectObject(hdc, app.font_bold);
        let p = current_path(app);
        text(
            hdc,
            &p,
            Rect {
                left: 256,
                top: 0,
                right: app.cw - 12,
                bottom: TOOLBAR_H - 2,
            },
            TEXT_MID,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    }
}

// ---------------- treemap（递归嵌套，仿 SpaceSniffer） ----------------
fn collect_block(
    hdc: Hdc,
    scan: &ScanResult,
    idx: u32,
    r: Tre,
    depth: u32,
    view_total: u64,
    hover: Option<u32>,
    font: Hfont,
    font_small: Hfont,
    drawn: &mut Vec<(Tre, u32)>,
) {
    if r.w < 2.0 || r.h < 2.0 {
        return;
    }
    let node = &scan.nodes[idx as usize];
    let hue = (idx as f64 * 23.7) % 360.0;
    let (s, v) = match depth {
        0 => (0.36, 0.94),
        1 => (0.26, 0.96),
        _ => (0.18, 0.98),
    };
    let color = if node.is_dir {
        hsv_color(hue, s, v)
    } else {
        hsv_color(hue, s * 0.55, 0.99)
    };
    let rr = Rect {
        left: r.x as i32,
        top: r.y as i32,
        right: (r.x + r.w) as i32,
        bottom: (r.y + r.h) as i32,
    };
    unsafe {
        fill(hdc, rr, color);
        frame(hdc, rr, WHITE);
    }
    drawn.push((r, idx));

    let has_label = match depth {
        0 => r.w > 46.0 && r.h > 15.0,
        1 => r.w > 64.0 && r.h > 20.0,
        _ => r.w > 110.0 && r.h > 26.0,
    };
    let label_h = if has_label {
        if depth == 0 {
            17.0
        } else {
            15.0
        }
    } else {
        0.0
    };
    // 标题条压暗一点，让父子块的标题行分得开
    if has_label {
        let hdr = hsv_color(
            hue,
            s,
            if node.is_dir {
                if depth == 0 {
                    v * 0.78
                } else {
                    v * 0.92
                }
            } else {
                v * 0.95
            },
        );
        unsafe {
            fill(
                hdc,
                Rect {
                    left: rr.left + 1,
                    top: rr.top + 1,
                    right: rr.right - 1,
                    bottom: rr.top + 1 + label_h as i32,
                },
                hdr,
            );
        }
    }

    // 子块：留出顶部标题条，剩下区域继续切
    if node.is_dir && depth < 3 {
        let ch = &scan.children[idx as usize];
        if !ch.is_empty() && r.w > 46.0 && r.h > 46.0 {
            let inner = Tre {
                x: r.x + 2.0,
                y: r.y + label_h + 6.0,
                w: r.w - 4.0,
                h: r.h - label_h - 9.0,
            };
            if inner.w > 10.0 && inner.h > 10.0 {
                let mut items: Vec<(u32, f64)> = Vec::new();
                for &c in ch {
                    let sz = scan.nodes[c as usize].disk;
                    if sz > 0 {
                        items.push((c, sz as f64));
                    }
                }
                let rects = squarify(&items, inner.x, inner.y, inner.w, inner.h);
                for (cr, ci) in rects {
                    collect_block(
                        hdc,
                        scan,
                        ci,
                        cr,
                        depth + 1,
                        view_total,
                        hover,
                        font,
                        font_small,
                        drawn,
                    );
                }
            }
        }
    }

    unsafe {
        if has_label {
            // 名称左对齐、大小右对齐，同一行，避免和子块标题打架
            let size_txt = fmt_size(node.disk);
            let reserve = if r.w > 120.0 { 64 } else { 0 };
            SelectObject(hdc, font);
            text(
                hdc,
                &node.name,
                Rect {
                    left: rr.left + 4,
                    top: rr.top + 1,
                    right: rr.right - 4 - reserve,
                    bottom: rr.top + 17,
                },
                TEXT_DARK,
                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            if reserve > 0 {
                SelectObject(hdc, font_small);
                text(
                    hdc,
                    &size_txt,
                    Rect {
                        left: rr.right - 4 - reserve,
                        top: rr.top + 2,
                        right: rr.right - 4,
                        bottom: rr.top + 17,
                    },
                    TEXT_MID,
                    DT_RIGHT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
        }
        let _ = view_total;
        if hover == Some(idx) {
            frame(hdc, rr, HOT_BLUE);
            frame(
                hdc,
                Rect {
                    left: rr.left + 1,
                    top: rr.top + 1,
                    right: rr.right - 1,
                    bottom: rr.bottom - 1,
                },
                HOT_BLUE,
            );
        }
    }
}

fn draw_treemap(hdc: Hdc, app: &mut App) {
    unsafe {
        fill(
            hdc,
            Rect {
                left: 0,
                top: TOOLBAR_H,
                right: app.cw,
                bottom: app.ch - STATUS_H,
            },
            CANVAS_BG,
        );
    }

    if app.scan.is_none() {
        unsafe {
            SelectObject(hdc, app.font_bold);
            let d = app.ctr.dirs.load(Ordering::Relaxed);
            let f = app.ctr.files.load(Ordering::Relaxed);
            text(
                hdc,
                &format!("正在扫描 {}", app.scan_path),
                Rect {
                    left: 24,
                    top: TOOLBAR_H + 24,
                    right: app.cw - 24,
                    bottom: TOOLBAR_H + 52,
                },
                TEXT_DARK,
                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(hdc, app.font);
            text(
                hdc,
                &format!(
                    "目录 {}    文件 {}    拒绝访问 {}    已用 {:.1}s",
                    d,
                    f,
                    app.ctr.denied.load(Ordering::Relaxed),
                    app.started.elapsed().as_secs_f32()
                ),
                Rect {
                    left: 24,
                    top: TOOLBAR_H + 54,
                    right: app.cw - 24,
                    bottom: TOOLBAR_H + 78,
                },
                TEXT_GRAY,
                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
        return;
    }

    let (font, font_small, hover, mouse, cw, ch, tops) = (
        app.font,
        app.font_small,
        app.hover,
        app.mouse,
        app.cw,
        app.ch,
        app.rects.clone(),
    );
    let mut drawn: Vec<(Tre, u32)> = Vec::new();
    let total: u64;
    let hover_node: Option<(String, u64, bool, u64)>;
    {
        let scan = app.scan.as_ref().unwrap();
        let cur = *app.stack.last().unwrap_or(&0);
        total = scan.nodes[cur as usize].disk.max(1);
        hover_node = hover.map(|h| {
            let n = &scan.nodes[h as usize];
            (n.name.clone(), n.disk, n.is_dir, total)
        });
        for (r, idx) in tops {
            collect_block(
                hdc,
                scan,
                idx,
                r,
                0,
                total,
                hover,
                font,
                font_small,
                &mut drawn,
            );
        }
    }
    app.drawn = drawn;
    let _ = total;

    // 悬停提示
    if let Some((name, disk, is_dir, total)) = hover_node {
        unsafe {
            let pct = disk as f64 * 100.0 / total.max(1) as f64;
            let tw = 380;
            let th = 62;
            let mut tx = mouse.x + 16;
            let mut ty = mouse.y + 18;
            if tx + tw > cw - 4 {
                tx = cw - tw - 4;
            }
            if ty + th > ch - STATUS_H - 4 {
                ty = ch - STATUS_H - th - 4;
            }
            let boxr = Rect {
                left: tx,
                top: ty,
                right: tx + tw,
                bottom: ty + th,
            };
            fill(hdc, boxr, TOOLTIP_BG);
            frame(hdc, boxr, TOOLTIP_LINE);
            SelectObject(hdc, font);
            text(
                hdc,
                &name,
                Rect {
                    left: tx + 7,
                    top: ty + 4,
                    right: tx + tw - 6,
                    bottom: ty + 22,
                },
                TEXT_DARK,
                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(hdc, font_small);
            text(
                hdc,
                &format!("{}   ({:.2}%)", fmt_size(disk), pct),
                Rect {
                    left: tx + 7,
                    top: ty + 22,
                    right: tx + tw - 6,
                    bottom: ty + 40,
                },
                TEXT_MID,
                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
            );
            text(
                hdc,
                if is_dir { "目录 · 左键进入" } else { "文件" },
                Rect {
                    left: tx + 7,
                    top: ty + 40,
                    right: tx + tw - 6,
                    bottom: ty + 58,
                },
                TEXT_GRAY,
                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
    }
}

fn draw_status(hdc: Hdc, app: &App) {
    unsafe {
        fill(
            hdc,
            Rect {
                left: 0,
                top: app.ch - STATUS_H,
                right: app.cw,
                bottom: app.ch,
            },
            BAR_BG,
        );
        fill(
            hdc,
            Rect {
                left: 0,
                top: app.ch - STATUS_H,
                right: app.cw,
                bottom: app.ch - STATUS_H + 1,
            },
            BAR_LINE,
        );
        let msg = match &app.scan {
            Some(scan) => {
                let idx = *app.stack.last().unwrap_or(&0) as usize;
                let node = &scan.nodes[idx];
                let pct = node.disk as f64 * 100.0 / scan.total.max(1) as f64;
                format!(
                    "当前  {} ({:.2}%)     整盘 {}    文件 {} / 目录 {}    拒绝访问 {}    {:.1}s",
                    fmt_size(node.disk),
                    pct,
                    fmt_size(scan.total),
                    scan.files,
                    scan.dirs,
                    scan.denied,
                    scan.secs
                )
            }
            None => format!("正在扫描 {} …", app.scan_path),
        };
        SelectObject(hdc, app.font_small);
        text(
            hdc,
            &msg,
            Rect {
                left: 8,
                top: app.ch - STATUS_H,
                right: app.cw - 8,
                bottom: app.ch,
            },
            TEXT_MID,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    }
}

fn draw(app: &mut App, hdc: Hdc) {
    draw_toolbar(hdc, app);
    draw_treemap(hdc, app);
    draw_status(hdc, app);
}

fn hit_test(app: &App, x: i32, y: i32) -> Option<u32> {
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
        SetTimer(hwnd, 1, 200, std::ptr::null());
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
    relayout(app);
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
            {
                let mut app = match APP.get().unwrap().lock() {
                    Ok(a) => a,
                    Err(_) => return,
                };
                if app.stack.len() > 1 {
                    app.stack.pop();
                    app.hover = None;
                    relayout(&mut app);
                }
            }
            unsafe {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
        CMD_ABOUT => unsafe {
            MessageBoxW(
                hwnd,
                wstr("spacescan 0.2.0\n\nWindows 磁盘占用扫描器\n纯 Rust + Win32，无第三方依赖\n\n左键进入目录 · 右键/Esc 返回 · F5 刷新").as_ptr(),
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
                let h = hit_test(&app, x, y);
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
            if let Ok(mut app) = APP.get().unwrap().lock() {
                if let Some(idx) = hit_test(&app, x, y) {
                    let is_dir = match &app.scan {
                        Some(s) => s.nodes[idx as usize].is_dir,
                        None => false,
                    };
                    if is_dir {
                        drill_to(&mut app, idx);
                    }
                }
            }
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
            let loading = match APP.get().unwrap().lock() {
                Ok(a) => a.loading,
                Err(_) => false,
            };
            if loading {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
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

    let win = CreatePopupMenu();
    AppendMenuW(win, MF_STRING, CMD_BACK, wstr("返回上级\tEsc").as_ptr());
    AppendMenuW(bar, MF_POPUP, win as usize, wstr("窗口(&W)").as_ptr());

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

        let font = CreateFontW(-15, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
        let font_small = CreateFontW(-13, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
        let font_bold = CreateFontW(-14, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());

        APP.set(Mutex::new(App {
            hwnd: 0,
            ctr: Arc::new(Counters::new()),
            scan: None,
            stack: vec![0],
            rects: Vec::new(),
            drawn: Vec::new(),
            hover: None,
            btn_hot: None,
            mouse: Point { x: 0, y: 0 },
            started: Instant::now(),
            loading: true,
            font,
            font_small,
            font_bold,
            cw: 1280,
            ch: 800,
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

        let title = wstr("spacescan");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            140,
            80,
            1320,
            860,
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
