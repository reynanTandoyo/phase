//! The two files of the pass store (T-382): the form of the main file, the

#[path = "support/select_store.rs"]
mod support;

use phase::select::store::Observations;
use phase::select::trace::Observation;
use std::fs;
use std::path::{Path, PathBuf};
use support::*;

// --------------------------------------------------------------------- size

#[test]
fn five_hundred_units_with_the_same_files_need_a_small_store_and_few_rewrites() {
    let folder = Folder::new();
    let mut store = folder.load();
    let shared = shared_files(6000);
    // Ten different sets, so the test itself needs little memory.
    let observed: Vec<Observations> = (0..10)
        .map(|n| {
            let mut observations = shared.clone();
            let group = Observation::Read(format!("src/group_{n}.js"));
            observations.insert(group, format!("{n:040x}"));
            observations.into()
        })
        .collect();

    let size = |path: PathBuf| fs::metadata(path).map_or(0, |file| file.len());
    let mut main = Vec::new();
    let mut rewrites = 0;
    let mut count_rewrite = |path: &Path| {
        let now = fs::read(path).unwrap();
        rewrites += usize::from(now != main);
        main = now;
    };
    for n in 0..500 {
        let file = format!("tests/unit_{n:03}.test.js");
        let mut pass = record(observed[n % observed.len()].clone());
        pass.inputs.insert(file.clone(), format!("{n:040x}"));
        store.record_pass(&format!("js:{file}"), pass);
        if n % 5 == 4 {
            store.add().unwrap();
            count_rewrite(&folder.main());
            assert!(size(folder.second()) <= size(folder.main()) / 4);
        }
    }
    store.save().unwrap();
    count_rewrite(&folder.main());

    // The first and the last time, and at most twice in between.
    assert!(rewrites <= 4, "the main file was written {rewrites} times");
    // In full, the paths and digests alone are more than 400 MB.
    assert!(size(folder.main()) < 2_000_000, "{}", size(folder.main()));
    assert!(!folder.second().exists());
    assert_eq!(folder.load(), store);
}
