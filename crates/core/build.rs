//! Packs the templates of ntc-templates (`data/ntc-templates`, kept as they
//! are published) into one compressed file, which `src/tables/library.rs`
//! takes into the program: a megabyte of text becomes a quarter of that.

use std::io::Write;
use std::path::Path;
use std::{env, fs};

fn main() {
    let folder = Path::new("data/ntc-templates");
    println!("cargo::rerun-if-changed={}", folder.display());
    println!("cargo::rerun-if-changed=build.rs");
    let mut names: Vec<String> = fs::read_dir(folder)
        .expect("the templates")
        .map(|entry| entry.expect("a template").file_name())
        .map(|name| name.into_string().expect("a plain file name"))
        .filter(|name| name == "index" || name.ends_with(".textfsm"))
        .collect();
    names.sort();
    // Each file: its name, its length, its text.
    let mut packed = Vec::new();
    for name in names {
        let text = fs::read_to_string(folder.join(&name)).expect("a template is UTF-8 text");
        packed.extend_from_slice(format!("{name}\n{}\n{text}", text.len()).as_bytes());
    }
    let out = Path::new(&env::var_os("OUT_DIR").expect("OUT_DIR")).join("ntc-templates.gz");
    let file = fs::File::create(out).expect("a file in OUT_DIR");
    let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::best());
    gz.write_all(&packed).expect("written");
    gz.finish().expect("written");
}
