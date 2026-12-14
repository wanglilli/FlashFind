use anyhow::{Result, ensure};

use std::{
    fs::{self, File},
    path::PathBuf,
    process::Command,
    time::Instant,
};
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let dir = PathBuf::from(&args[1]);
    fs::create_dir(&dir)?;
    let groups: usize = args[2].parse()?;
    let tmp = tempfile::Builder::new()
        .prefix("ff-ev-")
        .suffix(".noindex")
        .tempdir()?;
    let root = tmp.path();
    println!("FIXTURE,{}", root.display());
    let t = Instant::now();
    for g in 0..groups {
        let folder = root.join(format!("group_{g:03}"));
        fs::create_dir(&folder)?;
        for i in g * 1000..(g + 1) * 1000 {
            let f = File::create_new(folder.join(sample(i).0))?;
            let len = disk_size(i);
            if len > 0 {
                f.set_len(len)?
            }
        }
        if (g + 1) % 100 == 0 {
            println!("CREATED,{},{}", (g + 1) * 1000, t.elapsed().as_secs_f64());
        }
    }
    let scanner = std::env::current_exe()?
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("flashfind");
    for i in 0..3 {
        let target = dir.join(format!("{i}.ffi"));
        let status = Command::new(&scanner)
            .arg("index")
            .arg(&target)
            .arg(root)
            .status()?;
        ensure!(status.success(), "index failed");
        let idx = flashfind::Index::open(&target)?;
        ensure!(
            idx.len() == groups * 1001 && idx.search("folder:", 0, true)?.total == Some(groups),
            "count mismatch"
        );
        if i > 0 {
            fs::remove_file(target)?;
        }
    }
    tmp.close()?;
    println!("CLEANED,total_s={:.2}", t.elapsed().as_secs_f64());
    Ok(())
}
const KINDS: [(&str, &str); 20] = [
    ("采购合同_签署版", "pdf"),
    ("OrderService", "java"),
    ("IMG_2026", "jpg"),
    ("Q4 Project Report", "docx"),
    ("用户手册_文档", "pdf"),
    ("project_backup", "zip"),
    ("main_controller", "rs"),
    ("财务报表", "xlsx"),
    ("video_take", "mov"),
    ("Meeting Notes", "md"),
    ("export_final", "mp4"),
    ("release_2026", "dmg"),
    ("cache-entry", "json"),
    ("invoice", "pdf"),
    ("README", "txt"),
    ("合同修订", "docx"),
    ("录音文件", "m4a"),
    ("Capture", "png"),
    ("node-module", "js"),
    ("service_api", "rs"),
];
pub fn sample(n: usize) -> (String, u64) {
    let h = (n as u32).wrapping_mul(0x9e3779b1).rotate_left(11);
    let (prefix, ext) = KINDS[(h as usize) % KINDS.len()];
    let size = match ext {
        "mov" | "mp4" => h as u64,
        _ => h as u64 % 8_000_000,
    };
    (format!("{prefix}_{n:08}.{ext}"), size)
}
pub fn disk_size(i: usize) -> u64 {
    if i.is_multiple_of(10) {
        (i % 8192 + 1) as u64
    } else {
        0
    }
}
