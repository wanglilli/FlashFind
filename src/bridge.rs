//! macOS bridge. Published snapshot files are immutable. A separate atomic
//! patch contains the latest file metadata or a deletion marker for each path.
use super::*;
use crate::query::Scope;
use crate::scan::{Rules, parallel_scan};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap, HashMap},
    ffi::{CStr, CString, c_char},
    os::unix::fs::MetadataExt,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Instant,
};
const DELETED: i64 = i64::MIN;
const MAX_PATCH: usize = 8192;

#[derive(Deserialize)]
struct Source {
    file: PathBuf,
    label: String,
    offline: bool,
    id: String,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Request {
    Build {
        root: PathBuf,
        file: PathBuf,
        rules: Rules,
    },
    Update {
        root: PathBuf,
        file: PathBuf,
        rules: Rules,
        paths: Vec<PathBuf>,
        #[serde(default)]
        trees: Vec<PathBuf>,
    },
    Search {
        sources: Vec<Source>,
        query: String,
        filter: String,
        offset: usize,
        limit: usize,
        exact: bool,
        #[serde(default)]
        sort: OrderingSpec,
    },
}
fn mark(mask: &mut Vec<u64>, n: usize, i: usize) {
    if mask.is_empty() {
        mask.resize(n.div_ceil(64), 0);
    }
    mask[i / 64] |= 1 << (i % 64);
}
impl Index {
    fn locate(&self, h: &Hit) -> Result<Option<usize>> {
        let key = fold(&h.name);
        let mut low = 0;
        let mut high = self.len();
        while low < high {
            let mid = (low + high) / 2;
            if self.key(mid)? < key.as_bytes() {
                low = mid + 1
            } else {
                high = mid
            }
        }
        let parent = Path::new(&h.path)
            .parent()
            .and_then(Path::to_str)
            .context("invalid path")?;
        while low < self.len() && self.key(low)? == key.as_bytes() {
            // Repeated basenames such as .DS_Store should not allocate paths per candidate.
            if self.directory((self.col(4)[low] & !DIR) as usize)? == parent
                && self.original(low, self.key(low)?)? == h.name
            {
                return Ok(Some(low));
            }
            low += 1;
        }
        Ok(None)
    }
}
struct Layer {
    index: Index,
    hidden: Vec<u64>,
}
struct Mapped {
    stamp: (u64, u64),
    layers: Vec<Layer>,
    positions: HashMap<String, Option<usize>>,
}
fn ino(file: &Path) -> Result<u64> {
    match file.metadata() {
        Ok(m) => Ok(m.ino()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e.into()),
    }
}
impl Mapped {
    fn open(path: &Path, stamp: (u64, u64)) -> Result<Self> {
        let mut mapped = Self {
            stamp: (stamp.0, 0),
            layers: vec![Layer {
                index: Index::open(path)?,
                hidden: vec![],
            }],
            positions: HashMap::new(),
        };
        mapped.reload(path, stamp.1)?;
        Ok(mapped)
    }
    // Keep the (possibly multi-million row) immutable mapping when only the
    // small patch changes. Commit the new masks together after validation.
    fn reload(&mut self, path: &Path, ino: u64) -> Result<()> {
        let mut base_mask = Vec::new();
        let mut overlay = None;
        if ino != 0 {
            let patch = Index::open(path.with_extension("patch"))?;
            let mut hidden = vec![];
            let base = &self.layers.last().unwrap().index;
            if self.positions.len() + patch.len() > 2 * MAX_PATCH {
                self.positions.clear()
            }
            for i in 0..patch.len() {
                let h = patch.hit(i)?;
                if h.mtime == DELETED {
                    mark(&mut hidden, patch.len(), i)
                }
                let pos = if let Some(&cached) = self.positions.get(&h.path) {
                    cached
                } else {
                    let found = base.locate(&h)?;
                    self.positions.insert(h.path, found);
                    found
                };
                if let Some(j) = pos {
                    mark(&mut base_mask, base.len(), j)
                }
            }
            overlay = Some(Layer {
                index: patch,
                hidden,
            });
        }
        let mut base = self.layers.pop().unwrap();
        base.hidden = base_mask;
        self.layers.clear();
        self.layers.extend(overlay);
        self.layers.push(base);
        self.stamp.1 = ino;
        Ok(())
    }
}

#[cfg(test)]
fn update(root: &Path, file: &Path, rules: &Rules, paths: &[PathBuf]) -> Result<Value> {
    update_batch(root, file, rules, paths, &[])
}

type PatchRows = BTreeMap<PathBuf, (u64, i64, bool)>;
const MISSING: (u64, i64, bool) = (0, DELETED, false);

// Mark old descendants even when the directory was moved away before we
// received its event. Only read parent IDs when a base directory matched.
fn mask_subtrees(file: &Path, trees: &[&PathBuf], rows: &mut PatchRows) -> Result<bool> {
    for (path, value) in rows.iter_mut() {
        if trees.iter().any(|dir| path.starts_with(dir)) {
            *value = MISSING
        }
    }
    let idx = Index::open(file)?;
    let mut affected = vec![false; idx.dirs.len() - 1];
    let mut found = false;
    for (id, flag) in affected.iter_mut().enumerate() {
        let a = idx.dirs[id] as usize;
        let b = idx.dirs[id + 1] as usize - 1;
        let bytes = &idx.data[idx.originals_end + a..idx.originals_end + b];
        *flag = trees.iter().any(|dir| {
            bytes
                .strip_prefix(dir.as_os_str().as_encoded_bytes())
                .is_some_and(|rest| rest.is_empty() || rest[0] == b'/')
        });
        found |= *flag;
    }
    if found {
        for (i, parent) in idx.col(4).iter().enumerate() {
            if affected
                .get((parent & !DIR) as usize)
                .copied()
                .unwrap_or(false)
            {
                rows.insert(idx.hit(i)?.path.into(), MISSING);
                if rows.len() > MAX_PATCH {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

fn update_batch(
    root: &Path,
    file: &Path,
    rules: &Rules,
    paths: &[PathBuf],
    trees: &[PathBuf],
) -> Result<Value> {
    let patch = file.with_extension("patch");
    let mut rows = PatchRows::new();
    if patch.try_exists()? {
        let idx = Index::open(&patch)?;
        for i in 0..idx.len() {
            let h = idx.hit(i)?;
            rows.insert(PathBuf::from(h.path), (h.size, h.mtime, h.directory));
        }
    }
    let root_dev = fs::metadata(root)?.dev();
    let trees: Vec<_> = trees
        .iter()
        .filter(|p| **p != root && !rules.excludes(root, p))
        .collect();
    let rebuild = || Ok(json!({"rebuild":true}));
    if trees.len() > 32 || (!trees.is_empty() && !mask_subtrees(file, &trees, &mut rows)?) {
        return rebuild();
    }
    let mut changed = !trees.is_empty();
    let mut work: Vec<_> = paths
        .iter()
        .filter(|p| !trees.iter().any(|t| p.starts_with(t)))
        .map(|p| (p.clone(), false))
        .collect();
    work.extend(
        trees
            .iter()
            .filter(|p| !trees.iter().any(|q| *p != q && p.starts_with(q)))
            .map(|p| ((*p).clone(), true)),
    );
    let mut visited = 0;
    while let Some((path, subtree)) = work.pop() {
        if path == root || rules.excludes(root, &path) {
            continue;
        }
        visited += 1;
        if visited > MAX_PATCH {
            return rebuild();
        }
        let row = match path.symlink_metadata() {
            Ok(m) if m.dev() != root_dev && root != Path::new("/") => continue,
            Ok(m) if m.is_dir() => {
                if !subtree {
                    return rebuild();
                }
                let Ok(children) = fs::read_dir(&path) else {
                    return rebuild();
                };
                for child in children {
                    let Ok(entry) = child else { return rebuild() };
                    work.push((entry.path(), true));
                    if work.len() + visited > MAX_PATCH {
                        return rebuild();
                    }
                }
                (0, m.mtime(), true)
            }
            Ok(m) => (m.len(), m.mtime(), false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => MISSING,
            Err(e) => return Err(e.into()),
        };
        changed |= rows.insert(path, row) != Some(row);
        if rows.len() > MAX_PATCH {
            return rebuild();
        }
    }
    if !changed || rows.is_empty() {
        return Ok(json!({"rebuild":false,"changed":false}));
    }
    let tmp = tempfile::tempdir_in(file.parent().context("missing index directory")?)?;
    let target = tmp.path().join("changes");
    let mut b = Builder::new()?;
    for (path, (size, mtime, directory)) in rows {
        let dir = path.parent().and_then(Path::to_str).context("bad parent")?;
        let id = b.directory(dir)?;
        b.add(
            id,
            path.file_name()
                .and_then(|s| s.to_str())
                .context("bad name")?,
            directory,
            size,
            mtime,
        )?;
    }
    b.finish(&target)?;
    fs::rename(target, patch)?;
    Ok(json!({"rebuild":false,"changed":true}))
}

type Cache = HashMap<PathBuf, Mapped>;
fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(test)]
fn search(
    sources: &[Source],
    text: &str,
    filter: &str,
    offset: usize,
    limit: usize,
    exact: bool,
) -> Result<Value> {
    ordered_search(
        sources,
        text,
        filter,
        offset,
        limit,
        exact,
        OrderingSpec::default(),
    )
}

#[derive(Default, Clone, Copy, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum Column {
    #[default]
    Name,
    Path,
    Size,
    Date,
}
#[derive(Default, Clone, Copy, Deserialize, PartialEq, Debug)]
struct OrderingSpec {
    column: Column,
    descending: bool,
}

// Only retain keys and row numbers for the requested prefix. String keys
// borrow directly from the immutable mappings. Stable ties use source/layer
// order followed by the index's normalized-name row order.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key<'a> {
    Number(u64),
    Text(&'a [u8]),
    Descending(Reverse<&'a [u8]>),
}

fn ordered_search(
    sources: &[Source],
    text: &str,
    filter: &str,
    offset: usize,
    limit: usize,
    exact: bool,
    sort: OrderingSpec,
) -> Result<Value> {
    let t = Instant::now();
    ensure!(limit <= 500, "page too large");
    let q = Query::combined(text, filter)?;
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|key, _| sources.iter().any(|s| s.file == *key));
    for s in sources {
        let stamp = (ino(&s.file)?, ino(&s.file.with_extension("patch"))?);
        if let Some(mapped) = cache.get_mut(&s.file)
            && mapped.stamp.0 == stamp.0
        {
            if mapped.stamp.1 != stamp.1 {
                mapped.reload(&s.file, stamp.1)?
            }
        } else {
            cache.insert(s.file.clone(), Mapped::open(&s.file, stamp)?);
        }
    }
    let mut chunks = vec![];
    let cap = if limit == 0 {
        0
    } else {
        offset.saturating_add(limit)
    };
    if sort != OrderingSpec::default() && cap != 0 {
        let mut all = Vec::new();
        let mut top = BinaryHeap::new();
        let mut indexed = 0;
        let mut count = 0;
        for src in sources {
            for layer in &cache[&src.file].layers {
                let idx = &layer.index;
                let slot = all.len();
                all.push((src, idx));
                let hidden = &layer.hidden;
                let active = idx.len()
                    - hidden
                        .iter()
                        .map(|x| x.count_ones() as usize)
                        .sum::<usize>();
                indexed += active;
                let mut offer = |i: usize| -> Result<bool> {
                    let key = match sort.column {
                        Column::Size | Column::Date => {
                            let n = if sort.column == Column::Size {
                                idx.wide(8, i)
                            } else {
                                idx.wide(16, i) ^ (1 << 63)
                            };
                            Key::Number(if sort.descending { !n } else { n })
                        }
                        Column::Path => {
                            let id = (idx.col(4)[i] & !DIR) as usize;
                            let b = idx.dirs.get(id..=id + 1).context("bad directory")?;
                            let path = &idx.data[idx.originals_end + b[0] as usize
                                ..idx.originals_end + b[1] as usize - 1];
                            if sort.descending {
                                Key::Descending(Reverse(path))
                            } else {
                                Key::Text(path)
                            }
                        }
                        Column::Name => Key::Descending(Reverse(idx.key(i)?)),
                    };
                    // Reverse the row tie for descending names so the reverse
                    // traversal also handles duplicate basenames on later pages.
                    let tie = if sort.column == Column::Name {
                        usize::MAX - i
                    } else {
                        i
                    };
                    let row = (key, slot, tie);
                    if top.len() < cap {
                        top.push(row)
                    } else if top.peek().is_some_and(|worst| row < *worst) {
                        *top.peek_mut().unwrap() = row
                    }
                    Ok(true)
                };
                if q.empty() {
                    count += active;
                    let visible = |i: &usize| {
                        hidden
                            .get(*i / 64)
                            .is_none_or(|x| x & (1 << (*i % 64)) == 0)
                    };
                    if sort.column == Column::Name {
                        for i in (0..idx.len()).rev().filter(visible).take(cap) {
                            offer(i)?;
                        }
                    } else {
                        for i in (0..idx.len()).filter(visible) {
                            offer(i)?;
                        }
                    }
                } else {
                    let scope = Scope {
                        volume: &src.label,
                        offline: src.offline,
                        hidden,
                    };
                    if sort.column == Column::Name {
                        let mut tail = std::collections::VecDeque::new();
                        count += idx.visit(&q, &scope, |i| {
                            if tail.len() == cap {
                                tail.pop_front();
                            }
                            tail.push_back(i as u32);
                            Ok(true)
                        })?;
                        for id in tail.into_iter().rev() {
                            offer(id as usize)?;
                        }
                    } else {
                        count += idx.visit(&q, &scope, offer)?;
                    }
                }
            }
        }
        let mut hits = vec![];
        for (_, slot, tie) in top.into_sorted_vec().into_iter().skip(offset) {
            let i = if sort.column == Column::Name {
                usize::MAX - tie
            } else {
                tie
            };
            let (src, idx) = all[slot];
            hits.push(json!({"source":src.id,"hit":idx.hit(i)?,"offline":src.offline}));
        }
        return Ok(
            json!({"hits":hits,"total":count,"indexed":indexed,"ms":t.elapsed().as_secs_f64()*1000.}),
        );
    }
    let mut count = 0;
    let mut indexed = 0;
    for src in sources {
        for layer in &cache[&src.file].layers {
            let idx = &layer.index;
            let hidden = &layer.hidden;
            let active = idx.len()
                - hidden
                    .iter()
                    .map(|x| x.count_ones() as usize)
                    .sum::<usize>();
            indexed += active;
            let mut ids = Vec::new();
            let sequential = q.empty() && hidden.is_empty();
            let n = if q.empty() {
                if !sequential && cap > 0 {
                    ids.extend(
                        (0..idx.len())
                            .filter(|&i| hidden[i / 64] & (1u64 << (i % 64)) == 0)
                            .take(cap)
                            .map(|i| i as u32),
                    );
                }
                active
            } else {
                idx.visit(
                    &q,
                    &Scope {
                        volume: &src.label,
                        offline: src.offline,
                        hidden,
                    },
                    |i| {
                        if ids.len() < cap {
                            ids.push(i as u32)
                        }
                        Ok(exact || ids.len() < cap)
                    },
                )?
            };
            count += n;
            if cap != 0 && n > 0 {
                chunks.push((src, idx, ids, sequential, n.min(cap)))
            }
        }
    }
    // K-way merge by normalized name. Only materialize the visible page.
    let mut heap = BinaryHeap::new();
    let entry = |slot: usize, j: usize| -> Result<_> {
        let (_, idx, ids, seq, _) = &chunks[slot];
        let id = if *seq { j } else { ids[j] as usize };
        Ok(Reverse((idx.key(id)?, slot, j, id)))
    };
    for slot in 0..chunks.len() {
        heap.push(entry(slot, 0)?)
    }
    let mut hits = vec![];
    for k in 0..cap {
        let Some(Reverse((_, slot, j, id))) = heap.pop() else {
            break;
        };
        let (src, idx, _, _, len) = &chunks[slot];
        if k >= offset {
            hits.push(json!({"source":src.id,"hit":idx.hit(id)?,"offline":src.offline}))
        }
        if j + 1 < *len {
            heap.push(entry(slot, j + 1)?)
        }
    }
    Ok(json!({"hits":hits,"total":count,"indexed":indexed,"ms":t.elapsed().as_secs_f64()*1000.}))
}

fn execute(req: Request) -> Result<Value> {
    match req {
        Request::Build { root, file, rules } => {
            let mut b = Builder::new()?;
            let stats = parallel_scan(&mut b, &[root], &rules, &|| false)?;
            ensure!(
                stats.files + stats.folders > 0 || stats.skipped == 0,
                "无法读取所选目录，请检查权限"
            );
            let n = b.finish(file)?;
            Ok(json!({"count":n,"skipped":stats.skipped}))
        }
        Request::Update {
            root,
            file,
            rules,
            paths,
            trees,
        } => update_batch(&root, &file, &rules, &paths, &trees),
        Request::Search {
            sources,
            query,
            filter,
            offset,
            limit,
            exact,
            sort,
        } => ordered_search(&sources, &query, &filter, offset, limit, exact, sort),
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn ff_idle() {
    cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_request(input: *const c_char) -> *mut c_char {
    let response = std::panic::catch_unwind(|| -> Result<_> {
        ensure!(!input.is_null(), "null input");
        // SAFETY: Swift provides a borrowed, NUL-terminated UTF-8 JSON buffer.
        let raw = unsafe { CStr::from_ptr(input) }.to_bytes();
        execute(serde_json::from_slice(raw)?)
    });
    let v = match response {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => json!({"error":e.to_string()}),
        Err(_) => json!({"error":"索引读取失败，请重新扫描"}),
    };
    CString::new(v.to_string()).unwrap().into_raw()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_free(s: *mut c_char) {
    if !s.is_null() {
        // SAFETY: Swift returns each ff_request buffer exactly once.
        drop(unsafe { CString::from_raw(s) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_paging_and_offline_filters() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut sources = vec![];
        for k in 0..2 {
            let file = tmp.path().join(format!("{k}.ffi"));
            let mut b = Builder::new()?;
            let id = b.directory(&format!("/vol{k}"))?;
            for i in (k..1200).step_by(2) {
                b.add(id, &format!("r{i:04}.pdf"), false, 1, 0)?;
            }
            b.finish(&file)?;
            sources.push(Source {
                file,
                label: format!("disk{k}"),
                offline: k == 1,
                id: k.to_string(),
            });
        }
        let r = search(&sources, "r", "ext:pdf", 998, 50, false)?;
        assert_eq!(r["hits"][0]["hit"]["name"], "r0998.pdf");
        assert_eq!(r["hits"][49]["hit"]["name"], "r1047.pdf");
        assert_eq!(r["hits"][49]["offline"], true);
        assert_eq!(
            search(&sources, "r0 | r1", "vol:disk1 offline:", 0, 0, true)?["total"],
            600
        );
        assert_eq!(
            search(&sources, "!offline:", "vol:disk1", 0, 50, true)?["total"],
            0
        );
        ff_idle();
        assert_eq!(
            search(&sources, "", "", 1199, 50, true)?["hits"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        Ok(())
    }
    #[test]
    fn patch_replace_delete_reopen_and_exclusions() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?.join("files");
        let file = tmp.path().join("a.ffi");
        let rules = Rules {
            names: vec!["skip".into()],
            hidden: true,
            prefixes: vec![root.join("out")],
        };
        fs::create_dir(&root)?;
        for name in ["skip", "out"] {
            fs::create_dir(root.join(name))?;
            fs::write(root.join(name).join("z"), "")?;
        }
        let a = root.join("a.pdf");
        let b = root.join("b.pdf");
        let c = root.join("c.docx");
        let d = root.join(".hidden");
        for path in [&a, &b, &d] {
            fs::write(path, "x")?;
        }
        let built = execute(Request::Build {
            root: root.clone(),
            file: file.clone(),
            rules: rules.clone(),
        })?;
        assert_eq!(built["count"], 2);
        let sources = [Source {
            file: file.clone(),
            label: "Mac".into(),
            offline: false,
            id: "1".into(),
        }];
        fs::write(&a, "new")?;
        fs::remove_file(&b)?;
        fs::write(&c, "xx")?;
        update(
            &root,
            &file,
            &rules,
            &[a.clone(), b, c.clone(), d, root.join("skip/z")],
        )?;
        let r = search(&sources, "ext:pdf;docx", "", 0, 10, true)?;
        assert_eq!(r["indexed"], 2);
        assert_eq!(r["total"], 2);
        assert_eq!(r["hits"][0]["hit"]["size"], 3);
        assert_eq!(r["hits"][1]["hit"]["name"], "c.docx");
        fs::remove_file(&a)?;
        update(&root, &file, &rules, &[a])?;
        assert_eq!(search(&sources, "size:>1", "", 0, 5, true)?["total"], 1);
        ff_idle();
        assert_eq!(search(&sources, "", "", 0, 5, true)?["indexed"], 1);
        fs::create_dir(root.join("folder"))?;
        assert_eq!(
            update(&root, &file, &rules, &[root.join("folder")])?["rebuild"],
            true
        );
        Ok(())
    }
    #[test]
    fn directory_move_removes_old_descendants_but_not_siblings() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?.join("files");
        let file = tmp.path().join("a.ffi");
        let old = root.join("project");
        let new = root.join("renamed");
        let sibling = root.join("project2");
        fs::create_dir_all(old.join("nested"))?;
        fs::create_dir_all(&sibling)?;
        fs::write(old.join("nested/data.pdf"), "ok")?;
        fs::write(sibling.join("data.pdf"), "ok")?;
        let rules = Rules::default();
        execute(Request::Build {
            root: root.clone(),
            file: file.clone(),
            rules: rules.clone(),
        })?;
        let sources = [Source {
            file: file.clone(),
            label: "test".into(),
            id: "1".into(),
            offline: false,
        }];
        assert_eq!(search(&sources, "", "", 0, 50, true)?["total"], 5);
        fs::rename(&old, &new)?;
        update_batch(
            &root,
            &file,
            &rules,
            &[],
            &[old, new.clone(), new.join("nested")],
        )?;
        let r = search(&sources, "", "", 0, 50, true)?;
        assert_eq!(r["indexed"], 5);
        assert_eq!(r["hits"].as_array().unwrap().len(), 5);
        assert_eq!(search(&sources, "folder:", "", 0, 50, true)?["total"], 3);
        assert_eq!(
            search(&sources, "path:/project/", "", 0, 50, true)?["total"],
            0
        );
        assert_eq!(
            search(&sources, "path:/renamed/nested/", "", 0, 50, true)?["total"],
            1
        );
        assert_eq!(
            search(&sources, "path:/project2/", "", 0, 50, true)?["total"],
            1
        );
        fs::rename(&new, tmp.path().join("away"))?;
        update_batch(&root, &file, &rules, &[], &[new])?;
        ff_idle();
        let last = search(&sources, "", "", 1, 1, true)?;
        assert_eq!(last["indexed"], 2);
        assert_eq!(last["hits"][0]["hit"]["name"], "project2");
        Ok(())
    }
    #[test]
    fn redundant_file_events_do_not_replace_patch() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?.join("files");
        let file = tmp.path().join("a.ffi");
        fs::create_dir(&root)?;
        let rules = Rules::default();
        execute(Request::Build {
            root: root.clone(),
            file: file.clone(),
            rules: rules.clone(),
        })?;
        let paths = [root.join("abc")];
        fs::write(&paths[0], "data")?;
        assert_eq!(update(&root, &file, &rules, &paths)?["changed"], true);
        let original = ino(&file.with_extension("patch"))?;
        assert_eq!(update(&root, &file, &rules, &paths)?["changed"], false);
        assert_eq!(ino(&file.with_extension("patch"))?, original);
        Ok(())
    }
    #[test]
    fn all_columns_sort_globally_across_pages_and_sources() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut sources = vec![];
        for k in 0..2 {
            let file = tmp.path().join(format!("sort{k}.ffi"));
            let mut b = Builder::new()?;
            for i in (k..204).step_by(2) {
                let id = b.directory(&format!("/folder_{:04}", 203 - i))?;
                b.add(
                    id,
                    &format!("r{:04}.pdf", i),
                    false,
                    (i * 53 % 31) as u64,
                    i as i64 - 120,
                )?;
            }
            b.finish(&file)?;
            sources.push(Source {
                file,
                label: format!("{k}"),
                id: k.to_string(),
                offline: k == 1,
            });
        }
        for column in [Column::Name, Column::Size, Column::Path, Column::Date] {
            for descending in [false, true] {
                let sort = OrderingSpec { column, descending };
                for query in ["", "ext:pdf !r000"] {
                    let mut keys = vec![];
                    let mut seen = std::collections::HashSet::new();
                    for offset in (0..205).step_by(50) {
                        let r = ordered_search(&sources, query, "", offset, 50, true, sort)?;
                        for v in r["hits"].as_array().unwrap() {
                            let h = &v["hit"];
                            let name = h["name"].as_str().unwrap();
                            assert!(seen.insert(name.to_owned()));
                            let n = name[1..5].parse::<i64>()?;
                            keys.push(match column {
                                Column::Name => n,
                                Column::Path => 203 - n,
                                Column::Size => n * 53 % 31,
                                Column::Date => n - 120,
                            });
                        }
                    }
                    assert_eq!(seen.len(), if query.is_empty() { 204 } else { 194 });
                    if descending {
                        keys.reverse()
                    }
                    assert!(keys.is_sorted(), "{sort:?}");
                }
            }
        }
        Ok(())
    }
    #[test]
    fn suffix_and_size_shortcuts_match_general_predicates() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("b.ffi");
        let mut b = Builder::new()?;
        let id = b.directory("/")?;
        for (i, s) in [
            ".A",
            "ab",
            "x.b",
            "x.pdf",
            "x.pdfx",
            "z.PDF",
            "合同.文",
            "y.1234567",
            "zz.a",
        ]
        .iter()
        .enumerate()
        {
            b.add(id, s, i == 5, i as u64, 1)?;
        }
        b.finish(&file)?;
        let idx = Index::open(&file)?;
        for q in [
            "ext:a",
            "ext:a;b",
            "ext:pdf;文",
            "ext:1234567",
            "size:>3 ext:a;文",
            "size:<6",
            "size:3",
        ] {
            let a = idx.search(q, 50, true)?;
            let reference = idx.search(&format!("{q} | size:>10000"), 50, true)?;
            assert_eq!(a.hits, reference.hits, "{q}");
            assert_eq!(a.total, reference.total);
        }
        Ok(())
    }
}
