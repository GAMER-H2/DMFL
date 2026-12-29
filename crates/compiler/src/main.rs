//! `dmfl check FILE...` compiles files and shows errors and warnings.

use std::{path::Path, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let files = match args.split_first() {
        Some((c, files)) if c == "check" && !files.is_empty() => files,
        _ => {
            eprintln!("usage: dmfl check FILE...");
            return ExitCode::from(2);
        }
    };
    let mut ok = true;
    for f in files {
        let src = match std::fs::read_to_string(f) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{f}: {e}");
                ok = false;
                continue;
            }
        };
        let dir = Path::new(f).parent().unwrap_or(Path::new("")).to_path_buf();
        match dmfl_compiler::compile(f, &src, &|p| std::fs::read_to_string(dir.join(p)).ok()) {
            Ok(app) => {
                app.warnings.iter().for_each(|w| eprintln!("{w} (warning)"));
                println!("{f}: ok, {} functions, {} bytes of WebAssembly", app.program.funcs.len(), app.program.wasm.len());
            }
            Err(e) => {
                eprintln!("{e}");
                ok = false;
            }
        }
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
