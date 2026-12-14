use super::*;
use memchr::memmem::Finder;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone)]
enum Test {
    Name(Finder<'static>),
    Glob(String),
    Ext(Vec<String>),
    Path(String),
    Size(char, u64),
    Since(i64),
    Folder(bool),
    Volume(String),
    Offline,
}
#[derive(Clone)]
struct Group {
    seed: Option<Finder<'static>>,
    tests: Vec<(bool, Test)>,
}
pub struct Query(Vec<Group>);
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Hit {
    pub name: String,
    pub path: String,
    pub directory: bool,
    pub size: u64,
    pub mtime: i64,
}
#[derive(Debug)]
pub struct Page {
    pub hits: Vec<Hit>,
    pub total: Option<usize>,
}
fn amount(s: &str) -> Result<u64> {
    for (unit, factor) in [
        ("tib", 1u64 << 40),
        ("gib", 1 << 30),
        ("mib", 1 << 20),
        ("kib", 1 << 10),
        ("tb", 1_000_000_000_000),
        ("gb", 1_000_000_000),
        ("mb", 1_000_000),
        ("kb", 1000),
        ("b", 1),
        ("", 1),
    ] {
        if let Some(v) = s.strip_suffix(unit) {
            return v
                .parse::<u64>()?
                .checked_mul(factor)
                .context("size overflow");
        }
    }
    unreachable!()
}
fn glob(text: &[u8], pat: &str) -> bool {
    let Ok(text) = std::str::from_utf8(text) else {
        return false;
    };
    let (mut a, mut b) = (text, pat);
    let mut retry = None;
    while let Some(c) = a.chars().next() {
        match b.chars().next() {
            Some('*') => {
                b = &b[1..];
                retry = Some((a, b))
            }
            Some(p) if p == '?' || p == c => {
                a = &a[c.len_utf8()..];
                b = &b[p.len_utf8()..]
            }
            _ => {
                if let Some((tail, rest)) = retry {
                    let Some(t) = tail.chars().next() else {
                        return false;
                    };
                    a = &tail[t.len_utf8()..];
                    b = rest;
                    retry = Some((a, b))
                } else {
                    return false;
                }
            }
        }
    }
    b.trim_matches('*').is_empty()
}
impl Query {
    pub fn parse(input: &str) -> Result<Self> {
        ensure!(
            input.len() <= 4096 && !input.contains('\0'),
            "invalid query"
        );
        let mut words = vec![Vec::new()];
        let mut cur = String::new();
        let mut quoted = false;
        for ch in input.chars().chain([' ']) {
            if ch == '"' {
                quoted = !quoted
            } else if !quoted && (ch.is_whitespace() || ch == '|') {
                if !cur.is_empty() {
                    words.last_mut().unwrap().push(fold(&cur));
                    cur.clear()
                }
                if ch == '|' {
                    words.push(vec![])
                }
            } else {
                cur.push(ch)
            }
        }
        ensure!(!quoted, "unclosed quote");
        ensure!(
            words.len() == 1 || words.iter().all(|v| !v.is_empty()),
            "empty OR clause"
        );
        let mut groups = Vec::new();
        for list in words {
            let mut tests = vec![];
            let mut seed = None;
            let mut max = 0;
            for w in &list {
                let t = w.strip_prefix('!').unwrap_or(w);
                let neg = t != w;
                ensure!(!t.is_empty(), "missing operand");
                let test = if t == "offline:" {
                    Test::Offline
                } else if let Some(s) = t.strip_prefix("vol:") {
                    ensure!(!s.is_empty(), "missing volume");
                    Test::Volume(s.into())
                } else if t == "folder:" {
                    Test::Folder(true)
                } else if t == "file:" {
                    Test::Folder(false)
                } else if let Some(s) = t.strip_prefix("ext:") {
                    ensure!(s.split(';').all(|s| !s.is_empty()), "empty extension");
                    Test::Ext(s.split(';').map(str::to_owned).collect())
                } else if let Some(s) = t.strip_prefix("path:") {
                    ensure!(!s.is_empty(), "missing path");
                    Test::Path(s.to_owned())
                } else if let Some(s) = t.strip_prefix("size:") {
                    let op = s.chars().next().context("missing size")?;
                    let (op, s) = if matches!(op, '<' | '>' | '=') {
                        (op, &s[1..])
                    } else {
                        ('=', s)
                    };
                    Test::Size(op, amount(s)?)
                } else if let Some(s) = t.strip_prefix("dm:") {
                    let days = s
                        .strip_prefix("last")
                        .and_then(|s| s.strip_suffix("days"))
                        .context("use dm:last7days")?
                        .parse::<u32>()?;
                    Test::Since(
                        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64
                            - i64::from(days) * 86400,
                    )
                } else if t.contains(['*', '?']) {
                    Test::Glob(t.to_owned())
                } else {
                    let f = Finder::new(t).into_owned();
                    if !neg && t.len() > max {
                        max = t.len();
                        if let Some(old) = seed.replace(f) {
                            tests.push((false, Test::Name(old)))
                        }
                        continue;
                    }
                    Test::Name(f)
                };
                tests.push((neg, test))
            }
            groups.push(Group { seed, tests });
        }
        Ok(Self(groups))
    }
}
impl Index {
    pub fn search(&self, input: &str, limit: usize, exact: bool) -> Result<Page> {
        self.run(&Query::parse(input)?, limit, exact)
    }
    pub fn run(&self, q: &Query, limit: usize, exact: bool) -> Result<Page> {
        self.page(q, 0, limit, exact)
    }
    /// Return a stable slice in normalized name order without accumulating all hits.
    pub fn page(&self, q: &Query, offset: usize, limit: usize, exact: bool) -> Result<Page> {
        let mut hits = Vec::with_capacity(limit.min(128));
        let mut offset = offset;
        if q.empty() {
            if limit > 0 {
                for i in offset..offset.saturating_add(limit).min(self.rows) {
                    hits.push(self.hit(i)?)
                }
            }
            return Ok(Page {
                hits,
                total: exact.then_some(self.rows),
            });
        }
        let total = self.visit(q, &Scope::default(), |i| {
            if offset > 0 {
                offset -= 1
            } else if hits.len() < limit {
                hits.push(self.hit(i)?)
            }
            Ok(exact || hits.len() < limit)
        })?;
        Ok(Page {
            hits,
            total: exact.then_some(total),
        })
    }
    pub(crate) fn key(&self, i: usize) -> Result<&[u8]> {
        let o = self.offsets();
        self.names()
            .get(o[i] as usize..o[i + 1] as usize)
            .and_then(|s| s.strip_suffix(&[0]))
            .context("invalid name")
    }
    pub(crate) fn hit(&self, i: usize) -> Result<Hit> {
        let name = self.original(i, self.key(i)?)?;
        let p = self.col(4)[i];
        let path = Path::new(self.directory((p & !DIR) as usize)?)
            .join(&name)
            .to_string_lossy()
            .into_owned();
        Ok(Hit {
            name,
            path,
            size: self.wide(8, i),
            mtime: self.wide(16, i) as i64,
            directory: p & DIR != 0,
        })
    }
    pub(crate) fn visit(
        &self,
        q: &Query,
        scope: &Scope,
        mut accept: impl FnMut(usize) -> Result<bool>,
    ) -> Result<usize> {
        let names = self.names();
        let volume = fold(scope.volume);
        let off = self.offsets();
        let parents = self.col(4);
        let parent = |i: usize| (parents[i] & !DIR) as usize;
        // Evaluate path predicates once for each directory, not once per file.
        let mut masks = Vec::new();
        for group in &q.0 {
            let mut mask = Vec::new();
            if group.tests.iter().any(|(_, t)| matches!(t, Test::Path(_))) {
                for id in 0..self.dirs.len() - 1 {
                    let mut dir = fold(self.directory(id)?);
                    if !dir.ends_with('/') {
                        dir.push('/')
                    }
                    mask.push(group.tests.iter().all(|(neg, t)| match t {
                        Test::Path(s) => dir.contains(s) != *neg,
                        _ => true,
                    }));
                }
            }
            masks.push(mask);
        }
        let is_dir = |i: usize| parents[i] & DIR != 0;
        let check = |j: usize, g: &Group, i: usize, name: &[u8]| {
            if !masks[j].is_empty() && !masks[j].get(parent(i)).copied().unwrap_or(false) {
                return false;
            }
            g.tests.iter().all(|(neg, t)| {
                let matches = match t {
                    Test::Name(f) => f.find(name).is_some(),
                    Test::Glob(p) => glob(name, p),
                    Test::Ext(exts) => {
                        exts.iter().any(|ext| {
                            name.len() > ext.len()
                                && name[name.len() - ext.len() - 1] == b'.'
                                && name.ends_with(ext.as_bytes())
                        }) && !is_dir(i)
                    }
                    Test::Path(_) => return true,
                    Test::Size(op, n) => {
                        !is_dir(i)
                            && match op {
                                '<' => self.wide(8, i) < *n,
                                '>' => self.wide(8, i) > *n,
                                _ => self.wide(8, i) == *n,
                            }
                    }
                    Test::Since(t) => self.wide(16, i) as i64 >= *t,
                    Test::Folder(b) => is_dir(i) == *b,
                    Test::Offline => scope.offline,
                    Test::Volume(s) => volume.contains(s),
                };
                matches != *neg
            })
        };
        let single = q.0.len() == 1;
        let g = &q.0[0];
        let mut count = 0;
        // A single size constraint can reject rows from a contiguous column
        // before touching variable-length names or the extension filters.
        let size_gate = if single && g.seed.is_none() {
            g.tests.iter().find_map(|test| match test {
                (false, Test::Size(op, n)) => Some((*op, *n)),
                _ => None,
            })
        } else {
            None
        };
        if let Some((op, n)) = size_gate {
            for i in 0..self.rows {
                let size = self.wide(8, i);
                let ok = match op {
                    '>' => size > n,
                    '<' => size < n,
                    _ => size == n,
                };
                if ok && check(0, g, i, self.key(i)?) && !scope.masked(i) {
                    count += 1;
                    if !accept(i)? {
                        break;
                    }
                }
            }
            return Ok(count);
        }
        // Compile short suffixes into integer masks once per request.
        if single
            && g.seed.is_none()
            && let [(false, Test::Ext(exts))] = g.tests.as_slice()
            && exts.len() <= 2
            && exts.iter().all(|e| e.len() <= 7)
        {
            let pack = |ext: &str| {
                let mut bytes = [0u8; 8];
                let start = 7 - ext.len();
                bytes[start] = b'.';
                bytes[start + 1..].copy_from_slice(ext.as_bytes());
                (
                    u64::from_le_bytes(bytes),
                    u64::MAX << (start * 8),
                    ext.len() + 1,
                )
            };
            let a = pack(&exts[0]);
            let b = pack(exts.last().unwrap());
            for i in 0..self.rows {
                let start = off[i] as usize;
                let end = (off[i + 1] as usize).checked_sub(1).context("bad offset")?;
                ensure!(start <= end && end < names.len(), "bad name");
                let len = end - start;
                let tail = if end >= 8 {
                    u64::from_le_bytes(names[end - 8..end].try_into().unwrap())
                } else {
                    let mut buf = [0u8; 8];
                    buf[8 - len..].copy_from_slice(&names[start..end]);
                    u64::from_le_bytes(buf)
                };
                if ((len >= a.2 && tail & a.1 == a.0) || (len >= b.2 && tail & b.1 == b.0))
                    && !is_dir(i)
                    && !scope.masked(i)
                {
                    count += 1;
                    if !accept(i)? {
                        break;
                    }
                }
            }
            return Ok(count);
        }
        let mut i = 0;
        while i < self.rows {
            // NUL separates names. A valid literal cannot cross a record boundary.
            // Skip whole blocks with no match, then locate the matching row.
            if single && let Some(f) = &g.seed {
                let start = off[i] as usize;
                let end = (i + 256).min(self.rows);
                let block = names
                    .get(start..off[end] as usize)
                    .context("invalid block")?;
                let Some(at) = f.find(block) else {
                    i = end;
                    continue;
                };
                if start + at >= off[i + 1] as usize {
                    i += off[i + 1..end].partition_point(|&o| o as usize <= start + at);
                }
            }
            let name = names
                .get(off[i] as usize..off[i + 1] as usize)
                .and_then(|s| s.strip_suffix(&[0]))
                .context("bad name offset")?;
            let yes = if single {
                check(0, g, i, name)
            } else {
                q.0.iter().enumerate().any(|(j, g)| {
                    g.seed.as_ref().is_none_or(|f| f.find(name).is_some()) && check(j, g, i, name)
                })
            };
            if yes && !scope.masked(i) {
                count += 1;
                if !accept(i)? {
                    break;
                }
            }
            i += 1;
        }
        Ok(count)
    }
}
#[derive(Default)]
pub(crate) struct Scope<'a> {
    pub volume: &'a str,
    pub offline: bool,
    pub hidden: &'a [u64],
}
impl Scope<'_> {
    fn masked(&self, i: usize) -> bool {
        self.hidden
            .get(i / 64)
            .is_some_and(|b| b & (1u64 << (i % 64)) != 0)
    }
}
impl Query {
    pub(crate) fn empty(&self) -> bool {
        self.0.len() == 1 && self.0[0].seed.is_none() && self.0[0].tests.is_empty()
    }
}
impl Query {
    // A preset is ANDed with the entire user expression, including OR branches.
    pub(crate) fn combined(text: &str, preset: &str) -> Result<Self> {
        let user = Self::parse(text)?;
        if preset.trim().is_empty() {
            return Ok(user);
        }
        let filter = Self::parse(preset)?;
        ensure!(filter.0.len() * user.0.len() <= 64, "too many alternatives");
        let mut groups = vec![];
        for a in &user.0 {
            for b in &filter.0 {
                let mut g = a.clone();
                if let Some(seed) = b.seed.clone() {
                    if g.seed.is_none() {
                        g.seed = Some(seed)
                    } else {
                        g.tests.push((false, Test::Name(seed)))
                    }
                }
                g.tests.extend(b.tests.iter().cloned());
                groups.push(g);
            }
        }
        Ok(Self(groups))
    }
}
