//! Run manually with a generated million-row fixture. Never read a live app index.
use anyhow::{Result, ensure};
use flashfind::{Builder, Index};
use serde_json::{Value, json};
use std::ffi::{CStr, CString, c_char};
use std::{fs, path::Path, time::Instant};

unsafe extern "C" {
    fn ff_request(input: *const c_char) -> *mut c_char;
    fn ff_free(output: *mut c_char);
    fn ff_idle();
}

fn call(args: &Value) -> Result<Value> {
    let s = CString::new(args.to_string())?;
    // SAFETY: s stays alive for the call. ff_request returns an owned CString.
    let out = unsafe { ff_request(s.as_ptr()) };
    ensure!(!out.is_null(), "null response");
    let parsed = unsafe { serde_json::from_slice::<Value>(CStr::from_ptr(out).to_bytes()) };
    unsafe { ff_free(out) };
    let data = parsed?;
    ensure!(data["error"].is_null(), "{data}");
    Ok(data)
}

fn patch(file: &Path, n: usize) -> Result<()> {
    let base = Index::open(file)?;
    let hits = base.search("", 128, false)?.hits;
    let mut b = Builder::new()?;
    for h in hits {
        let parent = Path::new(&h.path).parent().unwrap().to_str().unwrap();
        let id = b.directory(parent)?;
        b.add(id, &h.name, h.directory, h.size + n as u64, h.mtime)?;
    }
    let stage = file.with_extension("next");
    b.finish(&stage)?;
    fs::rename(stage, file.with_extension("patch"))?;
    Ok(())
}
#[test]
#[ignore = "requires the offline target/million/0.ffi fixture"]
fn empty_search_with_patches() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut sources = vec![];
    let mut files = vec![];
    for i in 0..4 {
        let file = tmp.path().join(format!("{i}.ffi"));
        fs::copy("target/million/0.ffi", &file)?;
        patch(&file, 1)?;
        sources.push(
            json!({"file":file,"label":format!("Sample{i}"),"id":i.to_string(),"offline":true}),
        );
        files.push(file);
    }
    let args = json!({"op":"search","sources":sources,"query":"","filter":"","offset":0,"limit":50,"exact":true});
    let first = call(&args)?;
    println!(
        "offline four copies of 1,001,000 rows, 128 patch rows per copy, first engine call {:.3} ms",
        first["ms"].as_f64().unwrap()
    );
    let original = first["hits"][0]["hit"]["size"].as_u64().unwrap();
    for (n, replace) in [(500, false), (100, true)] {
        let mut times = Vec::new();
        for i in 0..n {
            if replace {
                patch(&files[0], i + 2)?
            }
            let start = Instant::now();
            let r = call(&args)?;
            times.push(start.elapsed().as_secs_f64() * 1000.);
            assert_eq!(r["total"], 4_004_000);
            assert_eq!(r["indexed"], 4_004_000);
            assert_eq!(r["hits"].as_array().unwrap().len(), 50);
            assert_eq!(
                r["hits"][0]["hit"]["size"],
                original + if replace { i as u64 + 1 } else { 0 }
            );
        }
        times.sort_by(f64::total_cmp);
        println!(
            "FFI round-trip, including JSON, excluding patch write. n={n} reload={replace} P50={:.3} P95={:.3} ms",
            times[n / 2 - 1],
            times[n * 95 / 100 - 1]
        );
    }
    for column in ["name", "size", "date", "path"] {
        let mut args = args.clone();
        args["sort"] = json!({"column":column,"descending":true});
        let mut times = Vec::new();
        for _ in 0..21 {
            let start = Instant::now();
            let r = call(&args)?;
            assert_eq!(r["total"], 4_004_000);
            assert_eq!(r["hits"].as_array().unwrap().len(), 50);
            times.push(start.elapsed().as_secs_f64() * 1000.);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "descending {column} FFI n=21 P50={:.3} P95={:.3} ms",
            times[10], times[19]
        );
    }
    unsafe { ff_idle() };
    Ok(())
}
