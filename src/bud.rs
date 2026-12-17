#[allow(dead_code)]
mod diagnostics;

use std::path::Path;
use std::{env, process};

fn usage() -> ! {
    eprintln!("bud - the Wyzer package manager & toolchain");
    eprintln!();
    eprintln!("usage:");
    eprintln!("  bud help <ERRXXXX>      show documentation for an error code");
    eprintln!("  bud check <file.wyz>    run the Wyzer checker");
    eprintln!("  bud run <file.wyz>      check and run a Wyzer program");
    eprintln!("  bud test [dir]          run .wyz tests (default: wyz_tests)");
    process::exit(2);
}

fn run_wyzer(args: &[&str]) -> ! {
    let exe = env::current_exe().ok();
    let wyzer_bin = exe
        .as_ref()
        .and_then(|p| p.parent())
        .map(|d| d.join("wyzer"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| Path::new("wyzer").to_path_buf());

    let status = process::Command::new(&wyzer_bin)
        .args(args)
        .status()
        .unwrap_or_else(|e| {
            eprintln!("bud: failed to invoke {}: {}", wyzer_bin.display(), e);
            process::exit(1);
        });
    process::exit(status.code().unwrap_or(1));
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("help") | Some("-h") | Some("--help") => {
            if let Some(code) = args.get(1) {
                match diagnostics::lookup(code) {
                    Some(doc) => {
                        println!("{} ({}): {}", doc.id, doc.code, doc.title);
                        println!();
                        println!("{}", doc.detail);
                    }
                    None => {
                        eprintln!("bud: unknown error code '{}'", code);
                        process::exit(1);
                    }
                }
            } else {
                usage();
            }
        }
        Some("check") => {
            let path = args.get(1).map(|s| s.as_str()).unwrap_or_else(|| usage());
            run_wyzer(&["check", path]);
        }
        Some("run") => {
            let path = args.get(1).map(|s| s.as_str()).unwrap_or_else(|| usage());
            run_wyzer(&["run", path]);
        }
        Some("test") => {
            if let Some(dir) = args.get(1) {
                run_wyzer(&["test", dir]);
            } else {
                run_wyzer(&["test"]);
            }
        }
        _ => usage(),
    }
}
