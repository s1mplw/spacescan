// 命令行版本：只输出到控制台，便于脚本调用
mod scan;

use scan::{fmt_size, run_scan, Counters};
use std::env;
use std::process;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        println!("用法: spacescan-cli.exe <目录> [--threads N] [--top N]");
        process::exit(2);
    }
    let target = args[1].trim_end_matches('\\').to_string();
    if !std::path::Path::new(&target).exists() {
        eprintln!("目录不存在或不可访问: {}", target);
        process::exit(1);
    }
    let mut threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(4);
    let mut top = 20usize;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--threads" if i + 1 < args.len() => {
                threads = args[i + 1].parse().unwrap_or(threads);
                i += 2;
            }
            "--top" if i + 1 < args.len() => {
                top = args[i + 1].parse().unwrap_or(top);
                i += 2;
            }
            _ => i += 1,
        }
    }

    let ctr = Arc::new(Counters::new());
    let ctr2 = ctr.clone();
    let t0 = Instant::now();
    // 进度条：单行刷新，绝不逐条打印
    let mon = std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(400));
            if done_flag() {
                break;
            }
            print!(
                "\r扫描中… 目录 {:<8} 文件 {:<10}",
                ctr2.dirs.load(Ordering::Relaxed),
                ctr2.files.load(Ordering::Relaxed)
            );
            let _ = std::io::Write::flush(&mut std::io::stdout());
        }
    });

    let res = run_scan(&target, threads, ctr.clone());
    DONE.store(true, Ordering::SeqCst);
    let _ = mon.join();
    println!("\r{:<64}", "");

    println!("扫描: {}", res.root);
    println!(
        "耗时: {:.2}s  线程: {}  目录: {}  文件: {}",
        res.secs, threads, res.dirs, res.files
    );
    println!(
        "占用: {}（逻辑大小 {}）",
        fmt_size(res.total),
        fmt_size(res.logical)
    );
    println!(
        "跳过: 拒绝访问目录 {}  锁定/取不到压缩大小 {}  重解析点 {}",
        res.denied, res.locked, res.reparse
    );
    let _ = t0;
    println!("--- Top {} ---", top);
    for &c in res.children[0].iter().take(top) {
        let n = &res.nodes[c as usize];
        let pct = if res.total > 0 {
            n.disk as f64 * 100.0 / res.total as f64
        } else {
            0.0
        };
        println!(
            "{:>10}  {:>6.2}%  {}{}",
            fmt_size(n.disk),
            pct,
            n.name,
            if n.is_dir { "\\" } else { "" }
        );
    }
}

// 扫描结束标志（供进度线程退出）
static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn done_flag() -> bool {
    DONE.load(Ordering::SeqCst)
}
