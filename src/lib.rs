//! Read-only, memory mapped, name-sorted file snapshots.
mod bridge;
mod build;
mod query;
mod scan;
use anyhow::{Context, Result, ensure};
pub use build::Builder;
use memmap2::Mmap;
pub use query::{Hit, Page, Query};
pub use scan::scan;
use std::{fs::File, path::Path};
use unicode_normalization::UnicodeNormalization;

const MAGIC: &[u8; 8] = b"FFIDX001";
const HEADER: usize = 32;
const DIR: u32 = 1 << 31;

fn fold(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.nfc().flat_map(char::to_lowercase).nfc().collect()
}

pub struct Index {
    data: Mmap,
    rows: usize,
    names_end: usize,
    originals_end: usize,
    dirs: Vec<u32>,
    _lock: File,
}
impl Index {
    /// Open an immutable snapshot. Keep it unchanged while mapped (new builds use
    /// separate inodes). Index files should live in a private local directory.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let file = File::open(path)?;
        file.lock_shared()?;
        // SAFETY: the builder never writes to an existing snapshot. As with any
        // file-backed mmap, external in-place modification is unsupported.
        let data = unsafe { Mmap::map(&file)? };
        ensure!(
            data.len() >= HEADER && &data[..8] == MAGIC,
            "unknown or truncated index"
        );
        let field = |i: usize| u64::from_le_bytes(data[i..i + 8].try_into().unwrap()) as usize;
        let rows = field(8);
        ensure!(rows <= u32::MAX as usize, "invalid count");
        let names_end = field(16);
        let originals_end = field(24);
        ensure!(
            names_end >= HEADER + 28 * rows + 4
                && names_end <= originals_end
                && originals_end <= data.len(),
            "invalid section boundaries"
        );
        let paths = std::str::from_utf8(&data[originals_end..])?;
        ensure!(paths.ends_with('\0'), "missing roots");
        ensure!(
            paths.len() <= u32::MAX as usize,
            "directory table exceeds 4 GiB"
        );
        let dirs = std::iter::once(0)
            .chain(memchr::memchr_iter(0, paths.as_bytes()).map(|n| (n + 1) as u32))
            .collect();
        let idx = Self {
            data,
            rows,
            names_end,
            originals_end,
            dirs,
            _lock: file,
        };
        ensure!(
            idx.offsets()[rows] as usize == idx.names().len(),
            "invalid name length"
        );
        Ok(idx)
    }
    fn directory(&self, id: usize) -> Result<&str> {
        let bounds = self.dirs.get(id..=id + 1).context("invalid directory id")?;
        let slice = &self.data
            [self.originals_end + bounds[0] as usize..self.originals_end + bounds[1] as usize - 1];
        Ok(std::str::from_utf8(slice)?)
    }
    pub fn len(&self) -> usize {
        self.rows
    }
    pub fn is_empty(&self) -> bool {
        self.rows == 0
    }
    pub fn bytes(&self) -> usize {
        self.data.len()
    }
    fn offsets(&self) -> &[u32] {
        bytemuck::cast_slice(&self.data[HEADER..HEADER + 4 * (self.rows + 1)])
    }
    fn col(&self, offset: usize) -> &[u32] {
        let start = HEADER + 4 + offset * self.rows;
        bytemuck::cast_slice(&self.data[start..start + 4 * self.rows])
    }
    fn wide(&self, offset: usize, row: usize) -> u64 {
        let start = HEADER + 4 + offset * self.rows + 8 * row;
        u64::from_le_bytes(self.data[start..start + 8].try_into().unwrap())
    }
    fn names(&self) -> &[u8] {
        &self.data[HEADER + 4 + 28 * self.rows..self.names_end]
    }
    fn original(&self, i: usize, name: &[u8]) -> Result<String> {
        let mask = self.col(24)[i];
        if mask & DIR != 0 {
            let start = self.names_end + (mask & !DIR) as usize;
            let raw = self
                .data
                .get(start..self.originals_end)
                .context("bad original offset")?;
            let n = memchr::memchr(0, raw).context("bad original")?;
            Ok(std::str::from_utf8(&raw[..n])?.to_owned())
        } else {
            let mut raw = name.to_vec();
            let mut bits = mask;
            while bits != 0 {
                raw.get_mut(bits.trailing_zeros() as usize)
                    .context("bad case mask")?
                    .make_ascii_uppercase();
                bits &= bits - 1;
            }
            Ok(String::from_utf8(raw)?)
        }
    }
}
