//! `gen_l12 OUTDIR`: writes the generated Layer I/II test streams (`l12gen::gen_l12_streams`) as
//! `OUTDIR/<name>.mp1` (Layer I) or `.mp2` (Layer II), for the precision gate
//! (`tools/precision.py`).
use mp3nav_core::header::Layer;

// Only the streams are used here, not the expected subband samples.
#[allow(dead_code)]
#[path = "../tests/common/l12gen.rs"]
mod l12gen;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, dir] = &args[..] else {
        eprintln!("usage: gen_l12 OUTDIR");
        std::process::exit(2);
    };
    let dir = std::path::Path::new(dir);
    std::fs::create_dir_all(dir).unwrap_or_else(|e| {
        eprintln!("{}: {e}", dir.display());
        std::process::exit(1);
    });
    for (name, spec) in l12gen::gen_l12_streams() {
        let ext = if spec.layer == Layer::I { "mp1" } else { "mp2" };
        let path = dir.join(format!("{name}.{ext}"));
        let data = l12gen::stream(&l12gen::generate(&spec));
        std::fs::write(&path, &data).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        });
        println!("{} {} bytes", path.display(), data.len());
    }
}
