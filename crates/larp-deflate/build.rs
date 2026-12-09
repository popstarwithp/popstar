//! Builds libdeflate's decompression (Eric Biggers, MIT; its COPYING beside its sources) from
//! `third-party/libdeflate-1.27` of this workspace: the DEFLATE and zlib decompressors, Adler-32,
//! its utilities and its processors' feature detection (x86 and ARM; the fast paths are chosen at
//! run time, so one binary suits every processor). No compression, no gzip, no CRC-32.

use std::path::Path;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third-party/libdeflate-1.27");
    println!("cargo:rerun-if-changed={}", root.display());
    assert!(root.join("libdeflate.h").exists(), "libdeflate: no sources at {}", root.display());
    let lib = root.join("lib");
    cc::Build::new()
        .include(&root)
        // (Its atomics, `stdatomic.h`, need C11: `/std:c11` under MSVC.)
        .std("c11")
        .files([
            lib.join("utils.c"),
            lib.join("x86").join("cpu_features.c"),
            lib.join("arm").join("cpu_features.c"),
            lib.join("deflate_decompress.c"),
            lib.join("zlib_decompress.c"),
            lib.join("adler32.c"),
        ])
        .warnings(false)
        .opt_level(2)
        .compile("larp_deflate");
}
