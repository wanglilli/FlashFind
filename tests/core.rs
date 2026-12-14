use anyhow::Result;
use flashfind::{Builder, Index, Query, scan};
use std::{
    fs,
    os::unix::{fs::MetadataExt, fs::symlink},
};
use tempfile::tempdir;
fn fixture() -> Result<Index> {
    let tmp = tempdir()?;
    let path = tmp.path().join("test");
    let mut b = Builder::new()?;
    let d = b.directory("/Work/甲")?;
    let e = b.directory("/Work/甲/target")?;
    for (id, name, folder, size) in [
        (d, "合同.docx", false, 1000),
        (d, "合同.PDF", false, 900),
        (d, "Café.TXT", false, 800),
        (d, "Cafe\u{301}.txt", false, 700),
        (d, "OrderService.java", false, 1_000_000_001),
        (e, "OrderService.java", false, 1_073_741_824),
        (e, "合同.pdf", true, 0),
        (d, "Group Report Final.csv", false, 0),
        (d, "abcdefghijklmnopqrstuvwxyzzabcdefgZ.RS", false, 55),
    ] {
        b.add(id, name, folder, size, 111111)?
    }
    b.finish(&path)?;
    Index::open(path)
}
#[test]
fn utf8_case_originals() -> Result<()> {
    let idx = fixture()?;
    let p = idx.search("cAFÉ", 80, true)?;
    assert_eq!(p.total, Some(2));
    let names = p.hits.into_iter().map(|h| h.name).collect::<Vec<_>>();
    assert!(names.contains(&"Cafe\u{301}.txt".to_string()));
    assert!(names.contains(&"Café.TXT".to_string()));
    assert_eq!(
        idx.search("ext:rs", 1, false)?.hits[0].name,
        "abcdefghijklmnopqrstuvwxyzzabcdefgZ.RS"
    );
    Ok(())
}
#[test]
fn combined_filters() -> Result<()> {
    let idx = fixture()?;
    for (q, want) in [
        ("", 9),
        ("file:", 8),
        ("folder:", 1),
        ("合同 ext:pdf;docx", 2),
        ("ORDER ext:java;rs !path:/target/", 1),
        ("path:甲/ !path:/target", 6 + 1),
        ("*合同.???", 2),
        ("??.docx", 1),
        ("size:>1gb", 2),
        ("size:>1gib", 0),
        ("size:1kB", 1),
        ("size:<1kb", 5),
        ("file: !合同", 6),
        ("\"report final\"", 1),
        ("order | 合同", 5),
        ("order | ext:java", 2),
        ("order service", 2),
        ("合同 !ext:pdf", 2),
        ("dm:last7days", 0),
    ] {
        assert_eq!(idx.search(q, 1, true)?.total, Some(want), "{q}");
    }
    Ok(())
}
#[test]
fn rejects_bad_query() {
    for q in [
        "foo|",
        "ext:",
        "dm:foo",
        "size:>xxx",
        "size:18446744073709551615gb",
        "\"",
        "!",
        "a\0b",
    ] {
        assert!(Query::parse(q).is_err(), "{q}")
    }
}
#[test]
fn snapshot_survives_disconnect_and_rejects_overwrite() -> Result<()> {
    let tmp = tempdir()?;
    let root = tmp.path().join("src");
    let other = tmp.path().join("外接盘");
    fs::create_dir_all(root.join("skip"))?;
    fs::create_dir_all(other.join("Nested"))?;
    fs::write(root.join("skip/secret.txt"), "abc")?;
    fs::write(root.join("Beta.txt"), "abc")?;
    fs::write(other.join("Nested/合同.pdf"), "abcde")?;
    symlink(&root, other.join("Nested/cycle"))?;
    let mut b = Builder::new()?;
    let stats = scan(
        &mut b,
        &[root.clone(), other.clone()],
        &["skip".to_string()],
    )?;
    assert_eq!(
        (stats.files, stats.folders, stats.excluded, stats.skipped),
        (3, 1, 1, 0)
    );
    #[cfg(target_os = "macos")]
    assert!(stats.bulk_calls >= 3);
    let path = tmp.path().join("index");
    assert_eq!(b.finish(&path)?, 4);
    let idx = Index::open(&path)?;
    let t = fs::metadata(other.join("Nested/合同.pdf"))?.mtime();
    fs::rename(other, tmp.path().join("moved"))?;
    let p = idx.search("合同", 1, true)?;
    assert!(p.hits[0].path.ends_with("/外接盘/Nested/合同.pdf"));
    assert_eq!((p.hits[0].size, p.hits[0].mtime), (5, t));
    assert_eq!(idx.search("secret", 1, true)?.total, Some(0));
    let mut other = Builder::new()?;
    other.directory("/")?;
    assert!(other.finish(&path).is_err());
    assert_eq!(Index::open(path)?.len(), 4);
    Ok(())
}
#[test]
fn rejects_overlapping_roots() -> Result<()> {
    let tmp = tempdir()?;
    let nested = tmp.path().join("sub");
    fs::create_dir(&nested)?;
    assert!(scan(&mut Builder::new()?, &[tmp.path().to_owned(), nested], &[]).is_err());
    Ok(())
}
#[test]
fn truncated_index() -> Result<()> {
    let tmp = tempdir()?;
    let p = tmp.path().join("bad");
    fs::write(&p, b"FFIDX001")?;
    assert!(Index::open(p).is_err());
    Ok(())
}
#[test]
fn empty_index() -> Result<()> {
    let tmp = tempdir()?;
    let p = tmp.path().join("empty");
    let mut b = Builder::new()?;
    b.directory("/")?;
    assert_eq!(b.finish(&p)?, 0);
    assert_eq!(Index::open(p)?.search("", 5, true)?.total, Some(0));
    Ok(())
}
#[test]
fn sorted_runs_match_independent_linear_search() -> Result<()> {
    let tmp = tempdir()?;
    let path = tmp.path().join("large");
    let mut b = Builder::new()?;
    let d = b.directory("/one")?;
    let mut names = Vec::new();
    for i in 0..70003u32 {
        let hash = i.wrapping_mul(0x9e3779b1);
        let s = format!(
            "{}-{hash:08x}-{i}.txt",
            if i % 3 == 0 { "合同" } else { "Test" }
        );
        b.add(d, &s, false, hash as u64, i as i64)?;
        names.push(s)
    }
    names.sort_by_cached_key(|s| s.to_lowercase());
    b.finish(&path)?;
    let idx = Index::open(path)?;
    for s in [
        "", "合", "7", "00", "zz", "e", "txt", "a2c", "0-", "-1", "567", "test",
    ] {
        let want = names
            .iter()
            .filter(|name| name.to_lowercase().contains(s))
            .collect::<Vec<_>>();
        let q = Query::parse(s)?;
        for skip in [0, 51, 257, 65537] {
            let page = idx.page(&q, skip, 50, true)?;
            assert_eq!(page.total, Some(want.len()), "{s}");
            assert_eq!(
                page.hits.iter().map(|h| &h.name).collect::<Vec<_>>(),
                want.iter().copied().skip(skip).take(50).collect::<Vec<_>>()
            );
            assert_eq!(page.hits, idx.page(&q, skip, 50, false)?.hits);
        }
    }
    Ok(())
}
