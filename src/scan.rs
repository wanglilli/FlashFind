use super::*;
use std::{fs, io, os::unix::fs::MetadataExt, path::PathBuf};
#[derive(Default, Debug)]
pub struct Stats {
    pub files: usize,
    pub folders: usize,
    pub skipped: usize,
    pub excluded: usize,
    pub bulk_calls: usize,
}
impl Stats {
    fn skip(&mut self, path: &Path, err: impl std::fmt::Display) {
        self.skipped += 1;
        if self.skipped <= 5 {
            eprintln!("skip {}: {}", path.display(), err)
        }
    }
}
struct Info {
    folder: bool,
    size: u64,
    time: i64,
    dev: u64,
}
fn stat(path: &Path) -> io::Result<Info> {
    let m = fs::symlink_metadata(path)?;
    Ok(Info {
        folder: m.is_dir(),
        size: m.len(),
        time: m.mtime(),
        dev: m.dev(),
    })
}

#[derive(Default, Clone, serde::Deserialize)]
#[serde(default)]
pub struct Rules {
    pub names: Vec<String>,
    pub prefixes: Vec<PathBuf>,
    pub hidden: bool,
}
impl Rules {
    pub fn excludes(&self, root: &Path, path: &Path) -> bool {
        self.prefixes.iter().any(|p| path.starts_with(p))
            || path.strip_prefix(root).map_or(true, |rel| {
                rel.iter().any(|p| {
                    let s = p.to_string_lossy();
                    self.hidden && s.starts_with('.') || self.names.iter().any(|x| x == &s)
                })
            })
    }
}
struct Job {
    dir: PathBuf,
    id: u32,
    dev: u64,
    root: bool,
}
enum Batch {
    Entries(u32, Vec<(String, Info)>, Vec<Job>),
    Done(Stats),
}

fn read_job(
    job: Job,
    rules: &Rules,
    buf: &mut [u8],
    output: &crossbeam_channel::Sender<Batch>,
) -> Result<()> {
    let mut stats = Stats::default();
    let mut rows = Vec::with_capacity(512);
    let mut children = vec![];
    let mut visit = |name: &str, attrs: Option<Info>, stats: &mut Stats| -> Result<()> {
        if name == "." || name == ".." {
            return Ok(());
        }
        if (rules.hidden && name.starts_with('.'))
            || rules.names.iter().any(|x| x == name)
            || (!rules.prefixes.is_empty()
                && rules.prefixes.iter().any(|x| {
                    x.parent() == Some(job.dir.as_path())
                        && x.file_name() == Some(std::ffi::OsStr::new(name))
                }))
            || (job.root && matches!(name, "Volumes" | "dev" | ".vol"))
            || (job.dir == Path::new("/System") && name == "Volumes")
        {
            stats.excluded += 1;
            return Ok(());
        }
        let info = match attrs {
            Some(i) => i,
            None => match stat(&job.dir.join(name)) {
                Ok(i) => i,
                Err(e) => {
                    stats.skip(&job.dir.join(name), e);
                    return Ok(());
                }
            },
        };
        // The system root includes firmlinks to the Data volume.
        if !job.root && job.dev != info.dev {
            stats.excluded += 1;
            return Ok(());
        }
        if info.folder {
            children.push(Job {
                dir: job.dir.join(name),
                id: 0,
                dev: info.dev,
                root: false,
            });
            stats.folders += 1;
        } else {
            stats.files += 1
        }
        rows.push((name.to_owned(), info));
        if rows.len() == 512 {
            output
                .send(Batch::Entries(
                    job.id,
                    std::mem::replace(&mut rows, Vec::with_capacity(512)),
                    std::mem::take(&mut children),
                ))
                .map_err(|_| anyhow::anyhow!("cancelled"))?;
        }
        Ok(())
    };
    #[cfg(target_os = "macos")]
    let done = bulk(&job.dir, buf, &mut stats, &mut visit)?;
    #[cfg(not(target_os = "macos"))]
    let done = false;
    if !done {
        match fs::read_dir(&job.dir) {
            Err(e) => stats.skip(&job.dir, e),
            Ok(iter) => {
                for entry in iter {
                    match entry {
                        Ok(item) => {
                            if let Some(name) = item.file_name().to_str() {
                                visit(name, None, &mut stats)?
                            } else {
                                stats.skip(&job.dir, "non-UTF8 name")
                            }
                        }
                        Err(e) => stats.skip(&job.dir, e),
                    }
                }
            }
        }
    }
    if !rows.is_empty() {
        let _ = output.send(Batch::Entries(job.id, rows, children));
    }
    let _ = output.send(Batch::Done(stats));
    Ok(())
}

pub fn scan(b: &mut Builder, roots: &[PathBuf], exclude: &[String]) -> Result<Stats> {
    parallel_scan(
        b,
        roots,
        &Rules {
            names: exclude.to_vec(),
            ..Rules::default()
        },
        &|| false,
    )
}
pub fn parallel_scan(
    b: &mut Builder,
    roots: &[PathBuf],
    rules: &Rules,
    cancel: &(dyn Fn() -> bool + Sync),
) -> Result<Stats> {
    ensure!(!roots.is_empty(), "no directory");
    let mut stats = Stats::default();
    let mut dirs = vec![];
    for root in roots {
        let p = root.canonicalize()?;
        let m = stat(&p)?;
        ensure!(m.folder, "not a directory");
        ensure!(
            !dirs
                .iter()
                .any(|j: &Job| j.dir.starts_with(&p) || p.starts_with(&j.dir)),
            "overlapping roots"
        );
        let id = b.directory(p.to_str().context("non-UTF8 path")?)?;
        dirs.push(Job {
            root: p == Path::new("/"),
            dir: p,
            id,
            dev: m.dev,
        });
    }
    let threads = std::thread::available_parallelism()
        .map_or(4, usize::from)
        .clamp(2, 8);
    std::thread::scope(|scope| -> Result<()> {
        let (jobs, rx) = crossbeam_channel::unbounded::<Job>();
        let (tx, output) = crossbeam_channel::bounded::<Batch>(threads * 2);
        for _ in 0..threads {
            let rx = rx.clone();
            let tx = tx.clone();
            scope.spawn(move || {
                let mut buf = vec![0u8; 128 * 1024];
                while let Ok(job) = rx.recv() {
                    if cancel() {
                        let _ = tx.send(Batch::Done(Stats::default()));
                        break;
                    }
                    let path = job.dir.clone();
                    if let Err(e) = read_job(job, rules, &mut buf, &tx) {
                        let mut s = Stats::default();
                        s.skip(&path, e);
                        if tx.send(Batch::Done(s)).is_err() {
                            break;
                        }
                    }
                }
            });
        }
        drop(tx);
        drop(rx);
        let mut pending = dirs.len();
        for job in dirs {
            jobs.send(job)
                .map_err(|_| anyhow::anyhow!("no scan workers"))?;
        }
        while pending > 0 {
            ensure!(!cancel(), "cancelled");
            match output.recv()? {
                Batch::Entries(id, rows, children) => {
                    for mut j in children {
                        j.id = b.directory(j.dir.to_str().context("non-UTF8 path")?)?;
                        jobs.send(j).map_err(|_| anyhow::anyhow!("cancelled"))?;
                        pending += 1;
                    }
                    for (name, a) in rows {
                        b.add(
                            id,
                            &name,
                            a.folder,
                            if a.folder { 0 } else { a.size },
                            a.time,
                        )?;
                    }
                }
                Batch::Done(s) => {
                    stats.files += s.files;
                    stats.folders += s.folders;
                    stats.skipped += s.skipped;
                    stats.excluded += s.excluded;
                    stats.bulk_calls += s.bulk_calls;
                    pending -= 1;
                }
            }
        }
        Ok(())
    })?;
    Ok(stats)
}
#[cfg(target_os = "macos")]
fn bulk(
    path: &Path,
    buf: &mut [u8],
    stats: &mut Stats,
    visit: &mut impl FnMut(&str, Option<Info>, &mut Stats) -> Result<()>,
) -> Result<bool> {
    use libc::*;
    use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};
    const ERROR: u32 = 0x20000000; // sys/attr.h ATTR_CMN_ERROR
    let file = match File::options()
        .read(true)
        .custom_flags(O_DIRECTORY | O_NOFOLLOW)
        .open(path)
    {
        Ok(f) => f,
        Err(e) => {
            stats.skip(path, e);
            return Ok(true);
        }
    };
    let fields = ATTR_CMN_NAME | ATTR_CMN_OBJTYPE | ATTR_CMN_MODTIME | ATTR_CMN_DEVID;
    let mut attr = attrlist {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: ATTR_CMN_RETURNED_ATTRS | ERROR | fields,
        volattr: 0,
        dirattr: 0,
        fileattr: ATTR_FILE_DATALENGTH,
        forkattr: 0,
    };
    let mut started = false;
    loop {
        // SAFETY: fd remains open and attr and buf are valid for this synchronous call.
        let n = unsafe {
            getattrlistbulk(
                file.as_raw_fd(),
                (&raw mut attr).cast(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
            )
        };
        if n < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if !started {
                return Ok(false);
            }
            stats.skip(path, error);
            return Ok(true);
        }
        if n == 0 {
            return Ok(true);
        }
        stats.bulk_calls += 1;
        started = true;
        let mut tail = &buf[..];
        for _ in 0..n {
            let len =
                u32::from_ne_bytes(tail.get(..4).context("short attribute block")?.try_into()?)
                    as usize;
            ensure!(len >= 24 && len <= tail.len(), "invalid attribute length");
            let (row, rest) = tail.split_at(len);
            tail = rest;
            let word = |i: usize| -> Result<u32> {
                Ok(u32::from_ne_bytes(
                    row.get(i..i + 4).context("short field")?.try_into()?,
                ))
            };
            let wide = |i: usize| -> Result<u64> {
                Ok(u64::from_ne_bytes(
                    row.get(i..i + 8).context("short field")?.try_into()?,
                ))
            };
            let common = word(4)?;
            let mut p = 24;
            if common & ERROR != 0 {
                let code = word(p)?;
                p += 4;
                if code != 0 {
                    stats.skip(path, io::Error::from_raw_os_error(code as i32));
                    continue;
                }
            }
            if common & ATTR_CMN_NAME == 0 {
                stats.skip(path, "missing filename");
                continue;
            }
            let start = p + word(p)? as usize;
            let raw = row
                .get(start..start + word(p + 4)? as usize)
                .and_then(|r| r.strip_suffix(&[0]))
                .context("invalid name reference")?;
            let Ok(name) = std::str::from_utf8(raw) else {
                stats.skip(path, "non-UTF8 filename");
                continue;
            };
            p += 8;
            // Attribute sets are packed in bit order, at four-byte alignment.
            let info = if common & fields == fields {
                let dev = word(p)? as u64;
                let folder = word(p + 4)? == 2; // VDIR
                let time = wide(p + 8)? as i64; // timespec.tv_sec
                if folder || word(16)? & ATTR_FILE_DATALENGTH != 0 {
                    Some(Info {
                        dev,
                        folder,
                        size: if folder { 0 } else { wide(p + 24)? },
                        time,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            visit(name, info, stats)?;
        }
    }
}
