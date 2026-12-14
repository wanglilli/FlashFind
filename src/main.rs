use anyhow::{Context, Result, bail, ensure};
use flashfind::{Builder, Index, scan};
use std::{
    hint::black_box,
    io::{self, Write},
    path::PathBuf,
    time::Instant,
};
fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[cfg(target_os = "macos")]
fn memory(label: &str) {
    // SAFETY: both calls initialize their version-specific output struct on success.
    unsafe {
        let mut info: libc::rusage_info_v4 = std::mem::zeroed();
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, (&raw mut info).cast()) == 0
            && libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0
        {
            let mb = |bytes: u64| bytes as f64 / 1048576.;
            println!(
                "mem {label} rss={:.2} peak_rss={:.2} footprint={:.2} peak_footprint={:.2} MiB",
                mb(info.ri_resident_size),
                mb(usage.ru_maxrss as u64),
                mb(info.ri_phys_footprint),
                mb(info.ri_lifetime_max_phys_footprint)
            );
        } else {
            eprintln!(
                "memory counters unavailable: {}",
                io::Error::last_os_error()
            )
        }
    }
}
#[cfg(not(target_os = "macos"))]
fn memory(_: &str) {}
fn display(idx: &Index, s: &str, offset: usize, limit: usize, exact: bool) -> Result<()> {
    let t = Instant::now();
    let page = idx.page(&flashfind::Query::parse(s)?, offset, limit, exact)?;
    let elapsed = ms(t);
    for h in &page.hits {
        println!(
            "{}\t{}\t{}",
            if h.directory {
                "DIR".into()
            } else {
                h.size.to_string()
            },
            h.mtime,
            h.path
        )
    }
    eprintln!(
        "shown={} total={} search={elapsed:.3}ms",
        page.hits.len(),
        page.total.map_or("—".into(), |n| n.to_string())
    );
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "flashfind index NEW.ffi ROOT... [--exclude NAME] | search INDEX QUERY [--offset N] [--limit N] [--count] | shell INDEX | bench INDEX [ROUNDS]";
    ensure!(args.len() >= 2, usage);
    let path = &args[1];
    let t = Instant::now();
    if args[0] == "index" {
        ensure!(
            !std::path::Path::new(path).exists(),
            "output already exists; choose another filename"
        );
        let mut roots = vec![];
        let mut exclusions = vec![];
        let mut a = args[2..].iter();
        while let Some(item) = a.next() {
            if item == "--exclude" {
                exclusions.push(a.next().context("missing excluded name")?.clone())
            } else {
                roots.push(PathBuf::from(item))
            }
        }
        let mut b = Builder::new()?;
        let stats = scan(&mut b, &roots, &exclusions)?;
        println!("scan_including_sorted_runs={:.2}ms {stats:?}", ms(t));
        ensure!(
            stats.files + stats.folders > 0 || stats.skipped == 0,
            "no readable entries"
        );
        let n = b.finish(path)?;
        println!(
            "index rows={n} bytes={} total={:.2}ms",
            std::fs::metadata(path)?.len(),
            ms(t)
        );
        memory("build");
        return Ok(());
    }
    let idx = Index::open(path)?;
    let open = ms(t);
    match args[0].as_str() {
        "search" => {
            let query = args.get(2).context(usage)?;
            let mut limit = 50;
            let mut offset = 0;
            let mut count = false;
            let mut a = args[3..].iter();
            while let Some(x) = a.next() {
                match x.as_str() {
                    "--offset" => offset = a.next().context("missing offset")?.parse()?,
                    "--limit" => limit = a.next().context("missing limit")?.parse()?,
                    "--count" => count = true,
                    _ => bail!(usage),
                }
            }
            display(&idx, query, offset, limit, count)?
        }
        "shell" => shell(path, idx)?,
        "bench" => bench(
            &idx,
            open,
            args.get(2).map(|r| r.parse()).transpose()?.unwrap_or(50),
        )?,
        _ => bail!(usage),
    }
    Ok(())
}
fn pct(v: &mut [f64], p: usize) -> f64 {
    v.sort_by(f64::total_cmp);
    v[(v.len() * p).div_ceil(100) - 1]
}
fn bench(idx: &Index, open: f64, rounds: usize) -> Result<()> {
    ensure!((1..=10000).contains(&rounds), "rounds must be 1..10000");
    println!(
        "rows={} bytes={} open={open:.3}ms rounds={rounds}",
        idx.len(),
        idx.bytes()
    );
    memory("open");
    let t = Instant::now();
    black_box(idx.search("合同", 50, false)?);
    println!("first_page_including_open={:.3}ms", ms(t) + open);
    const QUERIES: [&str; 20] = [
        "a",
        "文",
        "合同",
        "order",
        "report",
        "img_",
        "2026",
        "pdf",
        "backup",
        "Project",
        "9987",
        "00012345",
        "不存在-zzxyz",
        "service ext:java;rs",
        "ext:pdf;docx",
        "file: size:>4096",
        "path:/group_042/",
        "folder:",
        "!ext:png;jpg 合同",
        "q4 report",
    ];
    let mut counts = Vec::new();
    let mut times = vec![vec![Vec::new(); QUERIES.len()]; 2];
    for q in QUERIES {
        let full = idx.search(q, 50, true)?;
        let first = idx.search(q, 50, false)?;
        ensure!(first.hits == full.hits, "page mismatch: {q}");
        counts.push(full.total.unwrap());
    }
    memory("warm");
    for r in 0..rounds {
        for j in 0..QUERIES.len() {
            let i = (j * 7 + r * 13) % QUERIES.len();
            for k in [r % 2, 1 - r % 2] {
                let t = Instant::now();
                let page = black_box(idx.search(black_box(QUERIES[i]), 50, k == 1)?);
                let d = ms(t);
                ensure!(
                    page.hits.len() == counts[i].min(50)
                        && page.total == if k == 1 { Some(counts[i]) } else { None },
                    "count mismatch"
                );
                times[k][i].push(d)
            }
        }
    }
    println!("query\thits\tpage_P50_ms\tpage_P95_ms\twith_count_P50_ms\twith_count_P95_ms");
    for (i, q) in QUERIES.iter().enumerate() {
        print!("{q}\t{}", counts[i]);
        for samples in &mut times {
            print!(
                "\t{:.4}\t{:.4}",
                pct(&mut samples[i], 50),
                pct(&mut samples[i], 95)
            )
        }
        println!()
    }
    for (k, mode) in ["page", "with_count"].iter().enumerate() {
        let mut all: Vec<f64> = times[k].iter().flatten().copied().collect();
        println!(
            "mode={mode} n={} P50={:.4} P95={:.4} P99={:.4} max={:.4} ms",
            all.len(),
            pct(&mut all, 50),
            pct(&mut all, 95),
            pct(&mut all, 99),
            pct(&mut all, 100)
        );
    }
    memory("final");
    Ok(())
}

fn shell(path: &str, index: Index) -> Result<()> {
    use std::{
        io::BufRead,
        sync::mpsc::{RecvTimeoutError, sync_channel},
        time::Duration,
    };
    println!(
        "{} 条记录 · :next 下一页 · :count 统计 · :mem 内存 · :quit 退出",
        index.len()
    );
    let (tx, rx) = sync_channel(1);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut active = Some(index);
    let mut previous = String::new();
    let mut offset = 0usize;
    loop {
        print!("find> ");
        io::stdout().flush()?;
        let line = match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(x) => x?,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                // Drop the mapping while idle. Wait indefinitely for the next key.
                active = None;
                match rx.recv() {
                    Ok(x) => x?,
                    Err(_) => break,
                }
            }
        };
        match line.trim() {
            ":quit" => break,
            ":mem" => {
                memory(if active.is_some() { "active" } else { "idle" });
                continue;
            }
            ":count" => {}
            ":next" => offset = offset.saturating_add(50),
            text => {
                previous = text.to_owned();
                offset = 0;
            }
        }
        let start = Instant::now();
        if active.is_none() {
            active = Some(Index::open(path)?);
        }
        let idx = active.as_ref().unwrap();
        let exact = line.trim() == ":count";
        let results = flashfind::Query::parse(&previous)
            .and_then(|q| idx.page(&q, offset, if exact { 0 } else { 50 }, exact));
        let elapsed = ms(start);
        match results {
            Err(e) => eprintln!("{e}"),
            Ok(page) => {
                if let Some(n) = page.total {
                    println!("共匹配 {n} 项 · {elapsed:.3} ms");
                    continue;
                }
                if page.hits.is_empty() {
                    println!("没有更多结果 · {elapsed:.3} ms");
                    continue;
                }
                for h in &page.hits {
                    let size = if h.directory {
                        "目录".to_owned()
                    } else if h.size >= 1_000_000_000 {
                        format!("{:.2} GB", h.size as f64 / 1e9)
                    } else if h.size >= 1_000_000 {
                        format!("{:.1} MB", h.size as f64 / 1e6)
                    } else {
                        format!("{} B", h.size)
                    };
                    println!("{size:>12}  {}", h.path.replace(char::is_control, "�"));
                }
                println!(
                    "第 {}–{} 项 · 搜索 {elapsed:.3} ms",
                    offset + 1,
                    offset + page.hits.len()
                );
            }
        }
    }
    Ok(())
}
