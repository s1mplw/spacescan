// spacescan —— 快速磁盘占用扫描器（Rust，std only + Win32 直调）
// 设计要点：
// 1) 并行遍历，工作队列 + Condvar；不跟随重解析点（junction/symlink/OneDrive 占位）
// 2) 真实占用走 GetCompressedFileSizeW，失败只计数，绝不逐条打日志
// 3) 输出自包含 HTML（squarified treemap，可下钻），另行可选完整 JSON

use std::collections::VecDeque;
use std::env;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::process;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

// ============================ Win32 FFI ============================

#[repr(C)]
#[derive(Clone, Copy)]
struct FILETIME {
    lo: u32,
    hi: u32,
}

#[repr(C)]
struct WIN32_FIND_DATAW {
    attrs: u32,
    ctime: FILETIME,
    atime: FILETIME,
    mtime: FILETIME,
    size_hi: u32,
    size_lo: u32,
    reserved0: u32,
    reserved1: u32,
    name: [u16; 260],
    alt: [u16; 14],
}

const INVALID_HANDLE_VALUE: isize = -1;
const INVALID_FILE_SIZE: u32 = 0xFFFF_FFFF;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

#[link(name = "kernel32")]
extern "system" {
    fn FindFirstFileW(lp_file_name: *const u16, lp_find_file_data: *mut WIN32_FIND_DATAW) -> isize;
    fn FindNextFileW(h_find_file: isize, lp_find_file_data: *mut WIN32_FIND_DATAW) -> i32;
    fn FindClose(h_find_file: isize) -> i32;
    fn GetCompressedFileSizeW(lp_file_name: *const u16, lp_file_size_high: *mut u32) -> u32;
}

/// 转 UTF-16 并加 \\?\ 前缀，绕开 260 字符限制
fn wide(path: &str) -> Vec<u16> {
    let p = if path.starts_with("\\\\?\\") {
        path.to_string()
    } else {
        format!("\\\\?\\{}", path)
    };
    let mut v: Vec<u16> = p.encode_utf16().collect();
    v.push(0);
    v
}

fn utf16_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

// ============================ 数据结构 ============================

struct Node {
    parent: u32,
    name: String,
    disk: u64,
    logical: u64,
    is_dir: bool,
}

struct Entry {
    name: String,
    is_dir: bool,
    reparse: bool,
    logical: u64,
    disk: u64,
}

struct Job {
    path: String,
    node: u32,
}

struct Shared {
    q: Mutex<VecDeque<Job>>,
    cv: Condvar,
    /// 未完成任务数（含正在执行的）；归零即扫描结束
    pending: AtomicUsize,
    arena: Mutex<Vec<Node>>,
    files: AtomicUsize,
    dirs: AtomicUsize,
    denied: AtomicUsize,
    locked: AtomicUsize,
    reparse_skipped: AtomicUsize,
}

fn disk_size(path: &str, logical: u64, sh: &Shared) -> u64 {
    let w = wide(path);
    let mut high: u32 = 0;
    let low = unsafe { GetCompressedFileSizeW(w.as_ptr(), &mut high) };
    if low == INVALID_FILE_SIZE && high == 0xFFFF_FFFF {
        sh.locked.fetch_add(1, Ordering::Relaxed);
        return logical;
    }
    ((high as u64) << 32) | (low as u64)
}

/// 列目录；返回条目与是否整体被拒
fn list_dir(dir: &str, sh: &Shared) -> (Vec<Entry>, bool) {
    let mut out: Vec<Entry> = Vec::new();
    let pattern = format!("{}\\*", dir);
    let wp = wide(&pattern);
    let mut fd = WIN32_FIND_DATAW {
        attrs: 0,
        ctime: FILETIME { lo: 0, hi: 0 },
        atime: FILETIME { lo: 0, hi: 0 },
        mtime: FILETIME { lo: 0, hi: 0 },
        size_hi: 0,
        size_lo: 0,
        reserved0: 0,
        reserved1: 0,
        name: [0; 260],
        alt: [0; 14],
    };
    let h = unsafe { FindFirstFileW(wp.as_ptr(), &mut fd) };
    if h == INVALID_HANDLE_VALUE {
        sh.denied.fetch_add(1, Ordering::Relaxed);
        return (out, true);
    }
    loop {
        let name = utf16_to_string(&fd.name);
        if name != "." && name != ".." {
            let attrs = fd.attrs;
            let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
            let reparse = attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
            let logical = ((fd.size_hi as u64) << 32) | (fd.size_lo as u64);
            let disk = if is_dir || reparse {
                logical
            } else {
                let full = format!("{}\\{}", dir, name);
                disk_size(&full, logical, sh)
            };
            out.push(Entry {
                name,
                is_dir,
                reparse,
                logical,
                disk,
            });
        }
        let ok = unsafe { FindNextFileW(h, &mut fd) };
        if ok == 0 {
            break;
        }
    }
    unsafe { FindClose(h) };
    (out, false)
}

fn worker(sh: Arc<Shared>) {
    loop {
        let job = {
            let mut q = sh.q.lock().unwrap();
            loop {
                if let Some(j) = q.pop_front() {
                    break Some(j);
                }
                if sh.pending.load(Ordering::SeqCst) == 0 {
                    break None;
                }
                let (g, _) = sh
                    .cv
                    .wait_timeout(q, Duration::from_millis(20))
                    .unwrap();
                q = g;
            }
        };
        let job = match job {
            Some(j) => j,
            None => return,
        };

        let (entries, _denied) = list_dir(&job.path, &sh);

        // 先算文件真实占用（API 调用，放在锁外）
        let mut child_dirs: Vec<Entry> = Vec::new();
        let mut nodes: Vec<Node> = Vec::new();
        for e in entries {
            if e.is_dir && !e.reparse {
                child_dirs.push(e);
            } else {
                if e.reparse {
                    sh.reparse_skipped.fetch_add(1, Ordering::Relaxed);
                } else {
                    sh.files.fetch_add(1, Ordering::Relaxed);
                }
                nodes.push(Node {
                    parent: job.node,
                    name: e.name,
                    disk: e.disk,
                    logical: e.logical,
                    is_dir: false,
                });
            }
        }

        let mut new_jobs: Vec<Job> = Vec::with_capacity(child_dirs.len());
        {
            let mut arena = sh.arena.lock().unwrap();
            // 先把文件节点入栈（索引连续，一次锁）
            let base = arena.len() as u32;
            let n = nodes.len() as u32;
            arena.extend(nodes);
            // 子目录节点紧跟着分配
            for (i, d) in child_dirs.iter().enumerate() {
                let idx = base + n + i as u32;
                arena.push(Node {
                    parent: job.node,
                    name: d.name.clone(),
                    disk: 0,
                    logical: 0,
                    is_dir: true,
                });
                new_jobs.push(Job {
                    path: format!("{}\\{}", job.path, d.name),
                    node: idx,
                });
            }
        }

        sh.dirs.fetch_add(new_jobs.len(), Ordering::Relaxed);

        if !new_jobs.is_empty() {
            sh.pending.fetch_add(new_jobs.len(), Ordering::SeqCst);
            let mut q = sh.q.lock().unwrap();
            for j in new_jobs {
                q.push_back(j);
            }
        }
        sh.pending.fetch_sub(1, Ordering::SeqCst);
        sh.cv.notify_all();
    }
}

// ============================ 输出 ============================

fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o
}

fn fmt_size(b: u64) -> String {
    const U: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut i = 0;
    let mut f = b as f64;
    while f >= 1024.0 && i < U.len() - 1 {
        f /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{:.0} {}", f, U[i])
    } else {
        format!("{:.2} {}", f, U[i])
    }
}

/// 生成剪枝后的树 JSON：小于阈值的条目合并成 (其他 N 项)
fn json_tree(
    nodes: &[Node],
    children: &[Vec<u32>],
    idx: u32,
    out: &mut String,
    depth: u32,
    total: u64,
) {
    let n = &nodes[idx as usize];
    let _ = write!(
        out,
        "{{\"n\":\"{}\",\"s\":{},\"l\":{},\"d\":{},\"c\":[",
        json_escape(&n.name),
        n.disk,
        n.logical,
        if n.is_dir { 1 } else { 0 }
    );
    let ch = &children[idx as usize];
    if depth < 16 && !ch.is_empty() {
        let threshold = std::cmp::max(64 * 1024, n.disk / 1000);
        let mut kept: Vec<u32> = Vec::new();
        let mut agg = 0u64;
        let mut agg_n = 0u32;
        for &c in ch {
            if nodes[c as usize].disk >= threshold {
                kept.push(c);
            } else {
                agg += nodes[c as usize].disk;
                agg_n += 1;
            }
        }
        let mut first = true;
        for c in kept {
            if !first {
                out.push(',');
            }
            first = false;
            json_tree(nodes, children, c, out, depth + 1, total);
        }
        if agg_n > 0 {
            if !first {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"n\":\"(其他 {} 项)\",\"s\":{},\"l\":{},\"d\":0,\"c\":[]}}",
                agg_n, agg, agg
            );
        }
    }
    out.push_str("]}");
}

// ============================ 主流程 ============================

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        println!("用法: spacescan.exe <目录> [--out report.html] [--json data.json] [--threads N]");
        process::exit(2);
    }
    let mut target = args[1].clone();
    let mut out_html = String::new();
    let mut out_json = String::new();
    let mut threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(4);
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--out" if i + 1 < args.len() => {
                out_html = args[i + 1].clone();
                i += 2;
            }
            "--json" if i + 1 < args.len() => {
                out_json = args[i + 1].clone();
                i += 2;
            }
            "--threads" if i + 1 < args.len() => {
                threads = args[i + 1].parse().unwrap_or(threads);
                i += 2;
            }
            _ => i += 1,
        }
    }
    if threads < 1 {
        threads = 1;
    }
    if threads > 64 {
        threads = 64;
    }
    if !target.ends_with('\\') {
        target.push('\\');
    }
    let target = target.trim_end_matches('\\').to_string();
    let display = target.trim_start_matches("\\\\?\\").to_string();
    if !std::path::Path::new(&target).exists() {
        eprintln!("目录不存在或不可访问: {}", display);
        process::exit(1);
    }
    if out_html.is_empty() {
        out_html = format!("{}-report.html", display.replace(":\\", "_").replace(['\\', '/', ':'], "_"));
    }

    let t0 = Instant::now();
    let sh = Arc::new(Shared {
        q: Mutex::new(VecDeque::new()),
        cv: Condvar::new(),
        pending: AtomicUsize::new(1),
        arena: Mutex::new(vec![Node {
            parent: u32::MAX,
            name: display.clone(),
            disk: 0,
            logical: 0,
            is_dir: true,
        }]),
        files: AtomicUsize::new(0),
        dirs: AtomicUsize::new(0),
        denied: AtomicUsize::new(0),
        locked: AtomicUsize::new(0),
        reparse_skipped: AtomicUsize::new(0),
    });
    {
        let mut q = sh.q.lock().unwrap();
        q.push_back(Job {
            path: target.clone(),
            node: 0,
        });
    }

    // 进度监视：同一行刷新，绝不刷屏
    let done = Arc::new(AtomicBool::new(false));
    let mon = {
        let d = done.clone();
        let s = sh.clone();
        std::thread::spawn(move || {
            while !d.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(400));
                if d.load(Ordering::Relaxed) {
                    break;
                }
                print!(
                    "\r扫描中… 目录 {:<8} 文件 {:<10}",
                    s.dirs.load(Ordering::Relaxed),
                    s.files.load(Ordering::Relaxed)
                );
                let _ = std::io::stdout().flush();
            }
        })
    };

    let mut handles = Vec::new();
    for _ in 0..threads {
        let s = sh.clone();
        handles.push(std::thread::spawn(move || worker(s)));
    }
    for h in handles {
        let _ = h.join();
    }
    done.store(true, Ordering::Relaxed);
    let _ = mon.join();
    println!("\r{:<60}", "");

    let elapsed = t0.elapsed();
    let mut arena = std::mem::take(&mut *sh.arena.lock().unwrap());

    // 聚合：父节点索引一定小于子节点，倒序累加即可
    let n = arena.len();
    let mut children: Vec<Vec<u32>> = vec![Vec::new(); n];
    for i in 1..n {
        let p = arena[i].parent as usize;
        children[p].push(i as u32);
    }
    for i in (1..n).rev() {
        let (d, l, p) = (arena[i].disk, arena[i].logical, arena[i].parent as usize);
        arena[p].disk += d;
        arena[p].logical += l;
    }
    for i in 0..n {
        let ch = &mut children[i];
        ch.sort_by(|a, b| arena[*b as usize].disk.cmp(&arena[*a as usize].disk));
    }

    let total = arena[0].disk;
    let logical_total = arena[0].logical;

    // 控制台摘要
    println!("扫描: {}", display);
    println!(
        "耗时: {:.2}s  线程: {}  目录: {}  文件: {}",
        elapsed.as_secs_f64(),
        threads,
        sh.dirs.load(Ordering::Relaxed),
        sh.files.load(Ordering::Relaxed)
    );
    println!(
        "占用: {}（逻辑大小 {}）",
        fmt_size(total),
        fmt_size(logical_total)
    );
    println!(
        "跳过: 拒绝访问目录 {}  锁定/取不到压缩大小 {}  重解析点 {}",
        sh.denied.load(Ordering::Relaxed),
        sh.locked.load(Ordering::Relaxed),
        sh.reparse_skipped.load(Ordering::Relaxed)
    );
    println!("--- Top 20 ---");
    for &c in children[0].iter().take(20) {
        let c = &arena[c as usize];
        let pct = if total > 0 {
            c.disk as f64 * 100.0 / total as f64
        } else {
            0.0
        };
        println!(
            "{:>10}  {:>6.2}%  {}{}",
            fmt_size(c.disk),
            pct,
            c.name,
            if c.is_dir { "\\" } else { "" }
        );
    }

    // JSON
    let mut tree = String::with_capacity(4 * 1024 * 1024);
    json_tree(&arena, &children, 0, &mut tree, 0, total);
    if !out_json.is_empty() {
        let mut f = File::create(&out_json).expect("写 JSON 失败");
        f.write_all(tree.as_bytes()).ok();
        println!("JSON: {}", out_json);
    }

    // HTML
    let mut meta = String::new();
    let _ = write!(
        meta,
        "{{\"root\":\"{}\",\"total\":{},\"logical\":{},\"files\":{},\"dirs\":{},\"secs\":{:.2},\"denied\":{},\"locked\":{},\"reparse\":{},\"os\":\"{}\"}}",
        json_escape(&display),
        total,
        logical_total,
        sh.files.load(Ordering::Relaxed),
        sh.dirs.load(Ordering::Relaxed),
        elapsed.as_secs_f64(),
        sh.denied.load(Ordering::Relaxed),
        sh.locked.load(Ordering::Relaxed),
        sh.reparse_skipped.load(Ordering::Relaxed),
        std::env::consts::OS
    );
    let tpl = include_str!("viewer.html");
    let html = tpl
        .replace("__META__", &meta)
        .replace("__DATA__", &tree);
    match File::create(&out_html) {
        Ok(mut f) => {
            f.write_all(html.as_bytes()).ok();
            println!("报告: {}", out_html);
        }
        Err(e) => println!("写报告失败: {} ({})", out_html, e),
    }
}
