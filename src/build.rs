use super::*;
use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    io::{self, BufRead, BufReader, BufWriter, Seek, Write},
};
use tempfile::{NamedTempFile, tempfile};
const RUN: usize = 32_768;

// Sorting runs bound the heap instead of constructing a Vec<String> of all files.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct Entry {
    key: String,
    parent: u32,
    case: u32,
    size: u64,
    mtime: i64,
}
impl Entry {
    fn write(&self, w: &mut impl Write) -> Result<()> {
        w.write_all(self.key.as_bytes())?;
        w.write_all(&[0])?;
        w.write_all(&self.parent.to_le_bytes())?;
        w.write_all(&self.case.to_le_bytes())?;
        w.write_all(&self.size.to_le_bytes())?;
        w.write_all(&self.mtime.to_le_bytes())?;
        Ok(())
    }
    fn read(&mut self, r: &mut impl BufRead) -> Result<bool> {
        self.key.clear();
        if r.fill_buf()?.is_empty() {
            return Ok(false);
        }
        // Keys have no NULs, and are always valid UTF-8.
        let mut bytes = std::mem::take(&mut self.key).into_bytes();
        r.read_until(0, &mut bytes)?;
        ensure!(bytes.pop() == Some(0), "short sort run");
        self.key = String::from_utf8(bytes)?;
        let mut buf = [0; 24];
        r.read_exact(&mut buf)?;
        self.parent = u32::from_le_bytes(buf[..4].try_into()?);
        self.case = u32::from_le_bytes(buf[4..8].try_into()?);
        self.size = u64::from_le_bytes(buf[8..16].try_into()?);
        self.mtime = i64::from_le_bytes(buf[16..].try_into()?);
        Ok(true)
    }
}
type Sink = BufWriter<File>;
fn spool() -> Result<Sink> {
    Ok(BufWriter::with_capacity(65536, tempfile()?))
}
fn rewind(mut w: Sink) -> Result<File> {
    w.flush()?;
    w.rewind()?;
    Ok(w.into_inner()?)
}

pub struct Builder {
    dirs: Sink,
    dir_count: u32,
    buffer: Vec<Entry>,
    runs: Vec<BufReader<File>>,
    originals: Sink,
    original_len: u32,
}
impl Builder {
    pub fn new() -> Result<Self> {
        Ok(Self {
            dirs: spool()?,
            dir_count: 0,
            buffer: Vec::with_capacity(RUN),
            runs: vec![],
            originals: spool()?,
            original_len: 0,
        })
    }
    pub fn directory(&mut self, path: &str) -> Result<u32> {
        ensure!(
            !path.is_empty() && !path.contains('\0') && self.dir_count < DIR,
            "bad directory"
        );
        self.dirs.write_all(path.as_bytes())?;
        self.dirs.write_all(&[0])?;
        self.dir_count += 1;
        Ok(self.dir_count - 1)
    }
    pub fn add(
        &mut self,
        parent: u32,
        name: &str,
        is_dir: bool,
        size: u64,
        mtime: i64,
    ) -> Result<()> {
        ensure!(
            parent < self.dir_count && !name.is_empty() && !name.contains(['\0', '/']),
            "invalid entry"
        );
        let key = fold(name);
        // Most original names can be recovered with 31 case bits; keep a separate
        // copy only when normalization or a later uppercase character requires it.
        let mut case = 0;
        if key != name {
            if key.eq_ignore_ascii_case(name)
                && !name.as_bytes().iter().skip(31).any(u8::is_ascii_uppercase)
            {
                for (j, b) in name.bytes().take(31).enumerate() {
                    if b.is_ascii_uppercase() {
                        case |= 1 << j
                    }
                }
            } else {
                case = DIR | self.original_len;
                let end = self.original_len as usize + name.len() + 1;
                ensure!(end < DIR as usize, "original names exceed 2 GiB");
                self.originals.write_all(name.as_bytes())?;
                self.originals.write_all(&[0])?;
                self.original_len = end as u32;
            }
        }
        self.buffer.push(Entry {
            key,
            parent: parent | if is_dir { DIR } else { 0 },
            case,
            size,
            mtime,
        });
        if self.buffer.len() == RUN {
            self.flush_run()?
        }
        Ok(())
    }
    fn flush_run(&mut self) -> Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        self.buffer.sort_unstable();
        let mut file = spool()?;
        for e in self.buffer.drain(..) {
            e.write(&mut file)?
        }
        self.runs
            .push(BufReader::with_capacity(32768, rewind(file)?));
        Ok(())
    }
    /// Writes a new file atomically. Never truncate an index being searched.
    pub fn finish(mut self, path: impl AsRef<Path>) -> Result<usize> {
        ensure!(self.dir_count != 0, "no root");
        self.flush_run()?;
        drop(self.buffer);
        let path = path.as_ref();
        let tmp = NamedTempFile::new_in(path.parent().context("missing output directory")?)?;
        let mut out = BufWriter::with_capacity(65536, tmp);
        out.write_all(&[0; HEADER])?;
        let mut heap = BinaryHeap::new();
        for (id, r) in self.runs.iter_mut().enumerate() {
            let mut entry = Entry {
                key: String::new(),
                parent: 0,
                case: 0,
                size: 0,
                mtime: 0,
            };
            if entry.read(r)? {
                heap.push(Reverse((entry, id)))
            }
        }
        let (mut parents, mut sizes, mut times, mut cases, mut names) =
            (spool()?, spool()?, spool()?, spool()?, spool()?);
        let mut n = 0usize;
        let mut off = 0u32;
        while let Some(mut head) = heap.peek_mut() {
            let Reverse((e, id)) = &mut *head;
            out.write_all(&off.to_le_bytes())?;
            parents.write_all(&e.parent.to_le_bytes())?;
            sizes.write_all(&e.size.to_le_bytes())?;
            times.write_all(&e.mtime.to_le_bytes())?;
            cases.write_all(&e.case.to_le_bytes())?;
            names.write_all(e.key.as_bytes())?;
            names.write_all(&[0])?;
            off = off
                .checked_add(u32::try_from(e.key.len() + 1)?)
                .context("name data exceeds 4 GiB")?;
            n += 1;
            if !e.read(&mut self.runs[*id])? {
                std::collections::binary_heap::PeekMut::pop(head);
            }
        }
        out.write_all(&off.to_le_bytes())?;
        for col in [parents, sizes, times, cases, names] {
            io::copy(&mut rewind(col)?, &mut out)?;
        }
        let names_end = out.stream_position()?;
        io::copy(&mut rewind(self.originals)?, &mut out)?;
        let orig_end = out.stream_position()?;
        io::copy(&mut rewind(self.dirs)?, &mut out)?;
        out.rewind()?;
        out.write_all(MAGIC)?;
        for x in [n as u64, names_end, orig_end] {
            out.write_all(&x.to_le_bytes())?
        }
        out.flush()?;
        let tmp = out.into_inner()?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(path)?;
        Ok(n)
    }
}
