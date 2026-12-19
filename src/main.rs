#![windows_subsystem = "windows"]
// spacescan GUI：原生 Win32 窗口 + GDI 绘制 treemap，无第三方依赖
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
const CW_USEDEFAULT: i32 = -2147483648; // 0x80000000 as i32
const WM_DESTROY: u32 = 0x0002;
const WM_SIZE: u32 = 0x0005;
const WM_PAINT: u32 = 0x000F;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_KEYDOWN: u32 = 0x0100;
const WM_TIMER: u32 = 0x0113;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_GETMINMAXINFO: u32 = 0x0024;
const WM_APP_DONE: u32 = 0x8001;
const DT_LEFT: u32 = 0x0000;
const DT_TOP: u32 = 0x0000;
const DT_CENTER: u32 = 0x0001;
const DT_VCENTER: u32 = 0x0004;
const DT_SINGLELINE: u32 = 0x0020;
const DT_NOPREFIX: u32 = 0x0800;
const DT_END_ELLIPSIS: u32 = 0x8000;
const SRCCOPY: u32 = 0x00CC_0020;
const TRANSPARENT: i32 = 1;

// ---------------- 颜色 ----------------
fn colorref(r: u8, g: u8, b: u8) -> u32 {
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
    colorref(
        (((r1 + m) * 255.0) as u8),
        (((g1 + m) * 255.0) as u8),
        (((b1 + m) * 255.0) as u8),
    )
}

const BG: u32 = 0x0016_110E; // COLORREF(14,17,22)
const HEADER_BG: u32 = 0x0021_1A15;
const STATUS_BG: u32 = 0x001D_1611;
const TEXT: u32 = 0x00F3_EDE6;
const DIM: u32 = 0x00A5_958B;
const ACCENT: u32 = 0x00FF_A34D;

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
    hover: Option<u32>,
    mouse: Point,
    started: Instant,
    loading: bool,
    font: Hfont,
    font_small: Hfont,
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
    if sum <= 0.0 || mn <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = sum * sum;
    let side2 = side * side;
    (side2 * mx / s2).max(s2 / (side2 * mn))
}

fn layout_row(row: &[(u32, f64)], scale: f64, x: f64, y: f64, w: f64, h: f64) -> (Vec<(Tre, u32)>, f64, f64, f64, f64) {
    let sum: f64 = row.iter().map(|(_, s)| s * scale).sum();
    let mut out = Vec::new();
    if w >= h {
        let cw = if h > 0.0 { sum / h } else { 0.0 };
        let mut oy = y;
        for &(idx, sz) in row {
            let ch = if cw > 0.0 { sz * scale / cw } else { 0.0 };
            out.push((
                Tre {
                    x,
                    y: oy,
                    w: cw,
                    h: ch,
                },
                idx,
            ));
            oy += ch;
        }
        (out, x + cw, y, w - cw, h)
    } else {
        let chh = if w > 0.0 { sum / w } else { 0.0 };
        let mut ox = x;
        for &(idx, sz) in row {
            let cw = if chh > 0.0 { sz * scale / chh } else { 0.0 };
            out.push((
                Tre {
                    x: ox,
                    y,
                    w: cw,
                    h: chh,
                },
                idx,
            ));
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
unsafe fn draw_text(hdc: Hdc, s: &str, r: Rect, color: u32, flags: u32) {
    let mut rr = r;
    let w = wstr(s);
    SetTextColor(hdc, color);
    SetBkMode(hdc, TRANSPARENT);
    DrawTextW(hdc, w.as_ptr(), -1, &mut rr, flags);
}

unsafe fn fill(hdc: Hdc, r: Rect, color: u32) {
    let br = CreateSolidBrush(color);
    FillRect(hdc, &r, br);
    DeleteObject(br);
}

// ---------------- 布局与绘制 ----------------
const HEADER_H: i32 = 34;
const STATUS_H: i32 = 28;

fn relayout(app: &mut App) {
    app.rects.clear();
    let scan = match &app.scan {
        Some(s) => s,
        None => return,
    };
    let idx = *app.stack.last().unwrap_or(&0) as usize;
    let ch = &scan.children[idx];
    let mut items: Vec<(u32, f64)> = Vec::new();
    for &c in ch {
        let sz = scan.nodes[c as usize].disk;
        if sz > 0 {
            items.push((c, sz as f64));
        }
    }
    let x = 0.0;
    let y = HEADER_H as f64;
    let w = app.cw as f64;
    let h = (app.ch - HEADER_H - STATUS_H) as f64;
    app.rects = squarify(&items, x, y, w, h);
}

fn current_path(app: &App) -> String {
    let scan = match &app.scan {
        Some(s) => s,
        None => return String::from("扫描中…"),
    };
    let mut p = scan.root.clone();
    for &n in app.stack.iter().skip(1) {
        p.push('\\');
        p.push_str(&scan.nodes[n as usize].name);
    }
    p
}

fn draw(app: &App, hdc: Hdc) {
    unsafe {
        let full = Rect {
            left: 0,
            top: 0,
            right: app.cw,
            bottom: app.ch,
        };
        fill(hdc, full, BG);
        let old_font = SelectObject(hdc, app.font);

        // 顶部栏
        let head = Rect {
            left: 0,
            top: 0,
            right: app.cw,
            bottom: HEADER_H,
        };
        fill(hdc, head, HEADER_BG);
        if app.scan.is_some() {
            draw_text(
                hdc,
                &current_path(app),
                Rect {
                    left: 10,
                    top: 0,
                    right: app.cw - 10,
                    bottom: HEADER_H,
                },
                TEXT,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        } else {
            let c = app.ctr.files.load(Ordering::Relaxed);
            let d = app.ctr.dirs.load(Ordering::Relaxed);
            draw_text(
                hdc,
                &format!("正在扫描 {}  目录 {}  文件 {}", app.scan_path, d, c),
                Rect {
                    left: 10,
                    top: 0,
                    right: app.cw - 10,
                    bottom: HEADER_H,
                },
                ACCENT,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }

        // treemap
        if let Some(scan) = &app.scan {
            let idx = *app.stack.last().unwrap_or(&0) as usize;
            let total = scan.nodes[idx].disk.max(1);
            let hover = app.hover;
            for (i, (r, nidx)) in app.rects.iter().enumerate() {
                let node = &scan.nodes[*nidx as usize];
                let is_dir = node.is_dir;
                let hue = ((i as f64) * 47.0 + if is_dir { 12.0 } else { 0.0 }) % 360.0;
                let col = if is_dir {
                    hsv_color(hue, 0.42, 0.46)
                } else {
                    hsv_color(hue, 0.30, 0.34)
                };
                let rr = Rect {
                    left: r.x as i32,
                    top: r.y as i32,
                    right: (r.x + r.w) as i32,
                    bottom: (r.y + r.h) as i32,
                };
                if rr.right <= rr.left || rr.bottom <= rr.top {
                    continue;
                }
                fill(hdc, rr, col);
                // 边框
                fill(
                    hdc,
                    Rect {
                        left: rr.left,
                        top: rr.bottom - 1,
                        right: rr.right,
                        bottom: rr.bottom,
                    },
                    BG,
                );
                fill(
                    hdc,
                    Rect {
                        left: rr.right - 1,
                        top: rr.top,
                        right: rr.right,
                        bottom: rr.bottom,
                    },
                    BG,
                );
                if r.w > 68.0 && r.h > 20.0 {
                    let name = &node.name;
                    draw_text(
                        hdc,
                        name,
                        Rect {
                            left: rr.left + 5,
                            top: rr.top + 2,
                            right: rr.right - 4,
                            bottom: rr.top + 20,
                        },
                        TEXT,
                        DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                    );
                    if r.h > 36.0 {
                        SelectObject(hdc, app.font_small);
                        let pct = node.disk as f64 * 100.0 / total as f64;
                        draw_text(
                            hdc,
                            &format!("{}  ({:.1}%)", fmt_size(node.disk), pct),
                            Rect {
                                left: rr.left + 5,
                                top: rr.top + 20,
                                right: rr.right - 4,
                                bottom: rr.top + 36,
                            },
                            DIM,
                            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                        );
                        SelectObject(hdc, app.font);
                    }
                }
                if hover == Some(*nidx) {
                    // 高亮四边
                    for (a, b, c, d) in [
                        (rr.left, rr.top, rr.right, rr.top + 2),
                        (rr.left, rr.bottom - 2, rr.right, rr.bottom),
                        (rr.left, rr.top, rr.left + 2, rr.bottom),
                        (rr.right - 2, rr.top, rr.right, rr.bottom),
                    ] {
                        fill(
                            hdc,
                            Rect {
                                left: a,
                                top: b,
                                right: c,
                                bottom: d,
                            },
                            ACCENT,
                        );
                    }
                }
            }
        }

        // 状态栏
        let status = Rect {
            left: 0,
            top: app.ch - STATUS_H,
            right: app.cw,
            bottom: app.ch,
        };
        fill(hdc, status, STATUS_BG);
        let text = match &app.scan {
            Some(scan) => {
                let idx = *app.stack.last().unwrap_or(&0) as usize;
                let node = &scan.nodes[idx];
                let pct = node.disk as f64 * 100.0 / scan.total.max(1) as f64;
                let hover_part = match app.hover {
                    Some(h) => {
                        let hn = &scan.nodes[h as usize];
                        format!(
                            "  |  选中: {} {} ({})",
                            hn.name,
                            fmt_size(hn.disk),
                            current_path(app)
                        )
                    }
                    None => String::new(),
                };
                format!(
                    "当前 {}  ({:.2}%)  |  整盘 {}  |  文件 {} 目录 {}  |  拒绝 {} 锁定 {} 重解析点 {}  |  {:.1}s  |  右键/Esc 返回{}",
                    fmt_size(node.disk),
                    pct,
                    fmt_size(scan.total),
                    scan.files,
                    scan.dirs,
                    scan.denied,
                    scan.locked,
                    scan.reparse,
                    scan.secs,
                    hover_part
                )
            }
            None => {
                let d = app.ctr.dirs.load(Ordering::Relaxed);
                let f = app.ctr.files.load(Ordering::Relaxed);
                format!(
                    "扫描中… 目录 {} 文件 {} 拒绝 {}  |  {:.0}s",
                    d,
                    f,
                    app.ctr.denied.load(Ordering::Relaxed),
                    app.started.elapsed().as_secs_f32()
                )
            }
        };
        SelectObject(hdc, app.font_small);
        draw_text(
            hdc,
            &text,
            Rect {
                left: 10,
                top: app.ch - STATUS_H,
                right: app.cw - 8,
                bottom: app.ch - 4,
            },
            DIM,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(hdc, old_font);
    }
}

fn hit_test(app: &App, x: i32, y: i32) -> Option<u32> {
    for (r, idx) in &app.rects {
        let xf = x as f64;
        let yf = y as f64;
        if xf >= r.x && xf < r.x + r.w && yf >= r.y && yf < r.y + r.h {
            return Some(*idx);
        }
    }
    None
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
                let app = APP.get().unwrap().lock().unwrap();
                draw(&app, mem);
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
            {
                let mut app = APP.get().unwrap().lock().unwrap();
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
            {
                let mut app = APP.get().unwrap().lock().unwrap();
                app.mouse = Point { x, y };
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
            {
                let mut app = APP.get().unwrap().lock().unwrap();
                if let Some(idx) = hit_test(&app, x, y) {
                    let (is_dir, has_kids) = match &app.scan {
                        Some(s) => {
                            let n = &s.nodes[idx as usize];
                            (n.is_dir, !s.children[idx as usize].is_empty())
                        }
                        None => (false, false),
                    };
                    if is_dir && has_kids {
                        app.stack.push(idx);
                        app.hover = None;
                        relayout(&mut app);
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_RBUTTONUP => {
            {
                let mut app = APP.get().unwrap().lock().unwrap();
                if app.stack.len() > 1 {
                    app.stack.pop();
                    app.hover = None;
                    relayout(&mut app);
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_KEYDOWN => {
            if wp == 0x1B || wp == 0x08 {
                {
                    let mut app = APP.get().unwrap().lock().unwrap();
                    if app.stack.len() > 1 {
                        app.stack.pop();
                        app.hover = None;
                        relayout(&mut app);
                    }
                }
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_TIMER => {
            let loading = {
                let app = APP.get().unwrap().lock().unwrap();
                app.loading
            };
            if loading {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_APP_DONE => {
            {
                let mut app = APP.get().unwrap().lock().unwrap();
                let mut slot = SLOT.get().unwrap().lock().unwrap();
                if let Some(res) = slot.take() {
                    let title = format!("spacescan — {}  {}", res.root, fmt_size(res.total));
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

fn main() {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class_name = wstr("SpaceScanWnd");

        // 字体
        let face: Vec<u16> = "Microsoft YaHei UI\0".encode_utf16().collect();
        let font = CreateFontW(
            -15,
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            face.as_ptr(),
        );
        let font_small = CreateFontW(
            -13,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            face.as_ptr(),
        );

        APP.set(Mutex::new(App {
            hwnd: 0,
            ctr: Arc::new(Counters::new()),
            scan: None,
            stack: vec![0],
            rects: Vec::new(),
            hover: None,
            mouse: Point { x: 0, y: 0 },
            started: Instant::now(),
            loading: true,
            font,
            font_small,
            cw: 1200,
            ch: 760,
            scan_path: String::new(),
        }))
        .ok();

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
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1280,
            820,
            0,
            0,
            hinst,
            std::ptr::null_mut(),
        );
        if hwnd == 0 {
            return;
        }
        {
            let mut app = APP.get().unwrap().lock().unwrap();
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
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetFocus(hwnd);

        // 目标目录：命令行参数 > 文件夹选择框
        let arg = std::env::args().nth(1);
        let target = match arg {
            Some(p) => Some(p),
            None => pick_folder(hwnd),
        };
        let target = match target {
            Some(t) => t,
            None => {
                PostQuitMessage(0);
                String::new()
            }
        };

        if !target.is_empty() {
            {
                let mut app = APP.get().unwrap().lock().unwrap();
                app.scan_path = target.clone();
            }
            SLOT.set(Mutex::new(None)).ok();
            SetTimer(hwnd, 1, 200, std::ptr::null());
            let ctr = APP.get().unwrap().lock().unwrap().ctr.clone();
            let path = target.clone();
            std::thread::spawn(move || {
                let threads = std::thread::available_parallelism()
                    .map(|v| v.get())
                    .unwrap_or(4);
                let res = run_scan(&path, threads, ctr);
                if let Some(slot) = SLOT.get() {
                    *slot.lock().unwrap() = Some(res);
                }
                PostMessageW(hwnd, WM_APP_DONE, 0, 0);
            });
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
