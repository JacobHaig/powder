//! levelgen — chapter-1 level generator, validator, and headless playtester.
//!
//! Separate cargo project (own workspace) with a path dependency on the
//! `powder` engine crate. Owns `levels/` and `tools/levelgen/` only.
//!
//! Subcommands:
//!   generate            write the four chapter-1 levels to levels/*.json
//!   validate [--file P] check level JSONs against the schema (and, once the
//!                       engine's level loader lands, through it)
//!   playtest [--level N] [--pyre-spec]
//!                       run each level headlessly through the real engine
//!                       with scripted paints and check its level properties

mod level;
mod levels;
mod playtest;

use std::path::PathBuf;

use level::{validate, LevelFile};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("generate") => generate(&args),
        Some("validate") => validate_cmd(&args),
        Some("playtest") => playtest::run(&args),
        Some("-h") | Some("--help") | Some("help") => {
            help();
        }
        Some(other) => {
            eprintln!("unknown subcommand '{}'", other);
            help();
            std::process::exit(1);
        }
        None => {
            help();
            std::process::exit(1);
        }
    }
}

fn help() {
    eprintln!(
        "levelgen — chapter-1 level tooling\n\n\
         usage:\n  \
         \x20 levelgen generate [--out DIR]        write levels/*.json (deterministic)\n  \
         \x20 levelgen validate [--file PATH]      validate level JSONs against the schema\n  \
         \x20 levelgen playtest [--level N]        headless playtest of each level\n  \
         \x20 levelgen playtest --pyre-spec        run the L3 spec-lattice baseline experiment\n"
    );
}

/// Walk up from the CWD to the powder repo root (the dir holding
/// `docs/game-plan.md` and `src/lib.rs`).
pub fn find_repo_root() -> PathBuf {
    let mut dir = std::env::current_dir().expect("current dir");
    loop {
        if dir.join("docs").join("game-plan.md").exists() && dir.join("src").join("lib.rs").exists()
        {
            return dir;
        }
        if !dir.pop() {
            panic!(
                "could not find the powder repo root walking up from {:?}",
                std::env::current_dir()
            );
        }
    }
}

const LEVEL_FILENAMES: [&str; 4] = [
    "01-first-rain.json",
    "02-the-grove.json",
    "03-pyre.json",
    "04-the-dam.json",
];

fn generate(args: &[String]) {
    let out_dir = match args.iter().position(|a| a == "--out") {
        Some(i) => PathBuf::from(&args[i + 1]),
        None => find_repo_root().join("levels"),
    };
    std::fs::create_dir_all(&out_dir).expect("create levels dir");

    let built = levels::build_all();
    assert_eq!(built.len(), LEVEL_FILENAMES.len());
    for (fname, level) in LEVEL_FILENAMES.iter().zip(built.iter()) {
        let json = serde_json::to_string_pretty(level).expect("serialize level");
        let path = out_dir.join(fname);
        std::fs::write(&path, format!("{}\n", json)).unwrap_or_else(|e| {
            panic!("cannot write {}: {}", path.display(), e);
        });
        let runs = match &level.terrain {
            level::Terrain::Rle(r) => r.len(),
        };
        println!(
            "wrote {} ({} bytes, {} RLE runs) — {}",
            path.display(),
            json.len(),
            runs,
            levels::summarize(level)
        );
    }
    println!(
        "\ngenerated {} levels into {}",
        LEVEL_FILENAMES.len(),
        out_dir.display()
    );
}

fn validate_cmd(args: &[String]) {
    let files: Vec<PathBuf> = match args.iter().position(|a| a == "--file") {
        Some(i) => vec![PathBuf::from(&args[i + 1])],
        None => {
            let dir = find_repo_root().join("levels");
            let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
                .unwrap_or_else(|e| {
                    panic!(
                        "cannot read {} (run `levelgen generate` first): {}",
                        dir.display(),
                        e
                    )
                })
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().map(|x| x == "json").unwrap_or(false))
                .collect();
            v.sort();
            v
        }
    };

    let mut report = level::ValidationReport::default();
    let mut parsed = 0;
    for path in &files {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("cannot read {}: {}", path.display(), e));
        // 1. Authoring-side schema check (star ordering, palette sanity, …).
        match serde_json::from_str::<LevelFile>(&text) {
            Ok(level) => {
                parsed += 1;
                let mut r = validate(&level, &path.display().to_string());
                report.errors.append(&mut r.errors);
                report.warnings.append(&mut r.warnings);
            }
            Err(e) => report
                .errors
                .push(format!("{}: does not parse: {}", path.display(), e)),
        }
        // 2. Engine round-trip: the exact loader the game uses (task A3) —
        //    size, exact RLE coverage, zone ids, goal↔zone references.
        match powder::game::levels::load_level(path) {
            Ok(engine_level) => println!(
                "validated {} — engine loader OK ({})",
                path.display(),
                engine_level.name
            ),
            Err(e) => report
                .errors
                .push(format!("{}: engine loader rejected: {}", path.display(), e)),
        }
    }

    println!(
        "\nnote: every level round-trips through powder::game::levels::load_level \
         (engine A3) plus the authoring-side schema checks."
    );

    for w in &report.warnings {
        println!("warning: {}", w);
    }
    for e in &report.errors {
        eprintln!("error: {}", e);
    }
    if report.ok() && parsed > 0 {
        println!(
            "validate: OK — {} level(s), {} warning(s)",
            parsed,
            report.warnings.len()
        );
    } else {
        eprintln!(
            "validate: FAILED — {} error(s), {} warning(s)",
            report.errors.len(),
            report.warnings.len()
        );
        std::process::exit(1);
    }
}
