// 扫描内核（GUI 与 CLI 共用）：并行遍历 + 真实占用
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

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

pub struct Node {
    pub parent: u32,
    pub name: String,
    pub disk: u64,
    pub logical: u64,
    pub is_dir: bool,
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

/// 扫描过程中的实时计数（GUI 定时轮询用）
pub struct Counters {
    pub dirs: AtomicUsize,
    pub files: AtomicUsize,
    pub denied: AtomicUsize,
    pub locked: AtomicUsize,
    pub reparse: AtomicUsize,
}

impl Counters {
    pub fn new() -> Self {
        Counters {
            dirs: AtomicUsize::new(0),
            files: AtomicUsize::new(0),
            denied: AtomicUsize::new(0),
            locked: AtomicUsize::new(0),
            reparse: AtomicUsize::new(0),
        }
    }
}

struct Shared {
    q: Mutex<VecDeque<Job>>,
    cv: Condvar,
    pending: AtomicUsize,
    arena: Mutex<Vec<Node>>,
    ctr: Arc<Counters>,
}

fn disk_size(path: &str, logical: u64, ctr: &Counters) -> u64 {
    let w = wide(path);
    let mut high: u32 = 0;
    let low = unsafe { GetCompressedFileSizeW(w.as_ptr(), &mut high) };
    if low == INVALID_FILE_SIZE && high == INVALID_FILE_SIZE {
        ctr.locked.fetch_add(1, Ordering::Relaxed);
        return logical;
    }
    ((high as u64) << 32) | (low as u64)
}

fn list_dir(dir: &str, ctr: &Counters) -> Vec<Entry> {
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
        ctr.denied.fetch_add(1, Ordering::Relaxed);
        return out;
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
                disk_size(&format!("{}\\{}", dir, name), logical, ctr)
            };
            out.push(Entry {
                name,
                is_dir,
                reparse,
                logical,
                disk,
            });
        }
        if unsafe { FindNextFileW(h, &mut fd) } == 0 {
            break;
        }
    }
    unsafe { FindClose(h) };
    out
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
                let (g, _) = sh.cv.wait_timeout(q, Duration::from_millis(20)).unwrap();
                q = g;
            }
        };
        let job = match job {
            Some(j) => j,
            None => return,
        };

        let entries = list_dir(&job.path, &sh.ctr);
        let mut child_dirs: Vec<Entry> = Vec::new();
        let mut nodes: Vec<Node> = Vec::new();
        for e in entries {
            if e.is_dir && !e.reparse {
                child_dirs.push(e);
            } else {
                if e.reparse {
                    sh.ctr.reparse.fetch_add(1, Ordering::Relaxed);
                } else {
                    sh.ctr.files.fetch_add(1, Ordering::Relaxed);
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
            let base = arena.len() as u32;
            let n = nodes.len() as u32;
            arena.extend(nodes);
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

        sh.ctr
            .dirs
            .fetch_add(new_jobs.len(), Ordering::Relaxed);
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

pub struct ScanResult {
    pub root: String,
    pub nodes: Vec<Node>,
    pub children: Vec<Vec<u32>>,
    pub total: u64,
    pub logical: u64,
    pub files: usize,
    pub dirs: usize,
    pub denied: usize,
    pub locked: usize,
    pub reparse: usize,
    pub secs: f64,
}

/// 同步扫描（调用方负责放到后台线程里跑）
pub fn run_scan(target: &str, threads: usize, ctr: Arc<Counters>) -> ScanResult {
    let t0 = Instant::now();
    let display = target.trim_end_matches('\\').to_string();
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
        ctr: ctr.clone(),
    });
    sh.q.lock().unwrap().push_back(Job {
        path: display.clone(),
        node: 0,
    });

    let mut handles = Vec::new();
    for _ in 0..threads.max(1) {
        let s = sh.clone();
        handles.push(std::thread::spawn(move || worker(s)));
    }
    for h in handles {
        let _ = h.join();
    }

    let mut arena = std::mem::take(&mut *sh.arena.lock().unwrap());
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
    let logical = arena[0].logical;
    ScanResult {
        root: display,
        nodes: arena,
        children,
        total,
        logical,
        files: ctr.files.load(Ordering::Relaxed),
        dirs: ctr.dirs.load(Ordering::Relaxed),
        denied: ctr.denied.load(Ordering::Relaxed),
        locked: ctr.locked.load(Ordering::Relaxed),
        reparse: ctr.reparse.load(Ordering::Relaxed),
        secs: t0.elapsed().as_secs_f64(),
    }
}

pub fn fmt_size(b: u64) -> String {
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

// ===== Win32 文件夹选择器（GUI 用） =====

#[repr(C)]
struct BROWSEINFOW {
    hwnd_owner: isize,
    pidl_root: *const u8,
    psz_display_name: *mut u16,
    lpsz_title: *const u16,
    ul_flags: u32,
    lpfn: Option<unsafe extern "system" fn(isize, u32, isize, isize) -> i32>,
    l_param: isize,
    i_image: i32,
}

#[link(name = "shell32")]
extern "system" {
    fn SHBrowseForFolderW(bi: *mut BROWSEINFOW) -> *const u8;
    fn SHGetPathFromIDListW(pidl: *const u8, path: *mut u16) -> i32;
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(p: *const u8);
}

/// 弹系统「选择文件夹」对话框；取消返回 None
pub fn pick_folder(owner: isize) -> Option<String> {
    let title: Vec<u16> = "选择要扫描的目录\0".encode_utf16().collect();
    let mut buf = [0u16; 520];
    let mut bi = BROWSEINFOW {
        hwnd_owner: owner,
        pidl_root: std::ptr::null(),
        psz_display_name: buf.as_mut_ptr(),
        lpsz_title: title.as_ptr(),
        ul_flags: 0x0001 | 0x0040 | 0x0008, // RETURNONLYFSDIRS | NEWDIALOGSTYLE | EDITBOX
        lpfn: None,
        l_param: 0,
        i_image: 0,
    };
    unsafe {
        let pidl = SHBrowseForFolderW(&mut bi);
        if pidl.is_null() {
            return None;
        }
        let mut path = [0u16; 520];
        let ok = SHGetPathFromIDListW(pidl, path.as_mut_ptr());
        CoTaskMemFree(pidl);
        if ok == 0 {
            return None;
        }
        let s = utf16_to_string(&path);
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}
