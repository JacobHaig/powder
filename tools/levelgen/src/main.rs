//! levelgen — chapter-1 level generator, validator, and headless playtester.
//!
//! Separate cargo project (own workspace) with a path dependency on the
//! `powder` engine crate. Owns `levels/` and `tools/levelgen/` only.
//!
//! Subcommands:
//!   generate [--out DIR] [--check]
//!                       write the four chapter-1 levels to levels/*.json;
//!                       `--check` reports drift instead of writing
//!   validate [--file P]...
//!                       check level JSONs against the schema and the engine
//!                       loader (`powder::game::levels::load_level`)
//!   playtest [--level N] [--pyre-spec]
//!                       run each level headlessly through the real engine
//!                       with scripted paints and check its level properties
//!   check [--fast]      the fast authoring loop: generator drift + validate
//!                       + playtest (`--fast` skips the simulation)
//!   show [--file P]... [--ascii]
//!                       summarize level files; `--ascii` draws a terrain map
//!
//! Exit codes: 0 success · 1 validation/test/drift failure · 2 usage error.

mod level;
mod levels;
mod playtest;

use std::path::{Path, PathBuf};
use std::time::Instant;

use level::{validate, LevelFile};

const LEVEL_FILENAMES: [&str; 12] = [
    // Chapter 1 — fundamentals (flow, extinguish, erase, contain).
    "01-first-rain.json",
    "02-the-grove.json",
    "03-pyre.json",
    "04-the-dam.json",
    // Chapter 2 — heat & powder (Oil, Gunpowder, Lava).
    "05-oil-run.json",
    "06-powder-cache.json",
    "07-steam-and-stone.json",
    "08-the-oil-cache.json",
    // Chapter 3 — corrosion & life (Acid, Plant).
    "09-acid-bath.json",
    "10-the-green-clog.json",
    "11-sprouts.json",
    "12-blast-the-ridge.json",
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let code = dispatch(&args);
    std::process::exit(code);
}

fn dispatch(args: &[String]) -> i32 {
    match args.get(1).map(|s| s.as_str()) {
        None => {
            help(None);
            2
        }
        Some("-h") | Some("--help") | Some("help") => {
            help(second_word(args));
            0
        }
        Some("generate") => cmd_generate(&args[1..]),
        Some("validate") => cmd_validate(&args[1..]),
        Some("playtest") => playtest::run(&args[1..]),
        Some("check") => cmd_check(&args[1..]),
        Some("show") => cmd_show(&args[1..]),
        Some(other) => {
            eprintln!("levelgen: unknown subcommand '{}'", other);
            if let Some(suggestion) = nearest_command(other) {
                eprintln!("levelgen: did you mean '{}'?", suggestion);
            }
            eprintln!("run 'levelgen help' for the list of commands");
            2
        }
    }
}

/// The word after `help`, if any (`levelgen help validate`).
fn second_word(args: &[String]) -> Option<&str> {
    args.get(2).map(|s| s.as_str())
}

fn nearest_command(word: &str) -> Option<&'static str> {
    const COMMANDS: [&str; 6] = ["generate", "validate", "playtest", "check", "show", "help"];
    // Cheap heuristic: shared prefix first, then shortest edit distance.
    if let Some(c) = COMMANDS.iter().find(|c| c.starts_with(word)) {
        return Some(c);
    }
    COMMANDS
        .iter()
        .map(|c| (c, edit_distance(word, c)))
        .filter(|(_, d)| *d <= 2)
        .min_by_key(|(_, d)| *d)
        .map(|(c, _)| *c)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            curr[j + 1] = if ca == cb {
                prev[j]
            } else {
                prev[j].min(prev[j + 1]).min(curr[j]) + 1
            };
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

fn help(command: Option<&str>) {
    let out = match command {
        None => MAIN_HELP.to_string(),
        Some("generate") => GENERATE_HELP.to_string(),
        Some("validate") => VALIDATE_HELP.to_string(),
        Some("playtest") => PLAYTEST_HELP.to_string(),
        Some("check") => CHECK_HELP.to_string(),
        Some("show") => SHOW_HELP.to_string(),
        Some("help") => HELP_HELP.to_string(),
        Some(other) => {
            eprintln!("levelgen: no help for '{}'", other);
            eprintln!("run 'levelgen help' for the list of commands");
            return;
        }
    };
    println!("{}", out);
}

const MAIN_HELP: &str = "\
levelgen — chapter-1 level tooling for powder

usage:
  levelgen <command> [options]

commands:
  generate [--out DIR] [--check]
                             write levels/*.json (deterministic);
                             --check reports drift instead of writing
  validate [--file PATH]...  validate level JSONs (schema + engine loader);
                             with no --file, every levels/*.json
  playtest [--level N]       headless playtest of each level through the
              [--pyre-spec] engine (win/lose via the game's own GoalEvaluator)
  check [--fast]             the fast authoring loop: generator drift +
                             validate + playtest (--fast skips the simulation)
  show [--file PATH]...      summarize level files;
       [--ascii]             --ascii also draws a terrain map
  help [command]             this help, or one command's help

exit codes:
  0  success
  1  validation / playtest / drift failure
  2  usage error

typical loop (or just `make levels-check`):
  levelgen generate      # write levels/*.json
  levelgen validate      # schema + engine-loader checks
  levelgen playtest      # headless win/lose verification

See tools/levelgen/README.md and levels/README.md for the full workflow.";

const GENERATE_HELP: &str = "\
levelgen generate — write the chapter-1 levels to levels/*.json

usage:
  levelgen generate [--out DIR] [--check]

  --out DIR    write to DIR instead of <repo>/levels
  --check      do not write; compare the generated levels against the files
               on disk and exit 1 if they differ (or are missing)

Generation is deterministic (seeded LCG dune jitter, no RNG): re-running
produces byte-identical files. `--check` is the drift gate — use it (or
`levelgen check`) to confirm levels/ is in sync with the generator.";

const VALIDATE_HELP: &str = "\
levelgen validate — check level JSONs against the schema and the engine

usage:
  levelgen validate [--file PATH]...

  --file PATH  validate this file (repeatable); with no --file, every
               levels/*.json is validated

Each file is checked two ways:
  1. authoring-side schema (RLE coverage, element names, zone bounds/ids,
     goal cross-references, palette sanity, star ordering)
  2. the engine's own loader, powder::game::levels::load_level — the exact
     code path the game uses

Exit code 1 if any file has an error.";

const PLAYTEST_HELP: &str = "\
levelgen playtest — headless playtest of each level through the real engine

usage:
  levelgen playtest [--level N] [--pyre-spec]

  --level N    only the level whose file starts with N (e.g. --level 2 runs
               02-the-grove.json); errors if no level matches
  --pyre-spec  run the L3 spec-lattice baseline experiment (report only)

Every level is loaded through powder::game::levels::load_level and applied
with apply_level (fresh in-memory chunks — never the on-disk world/chunks/
state); win/lose is judged by the engine's GoalEvaluator with scripted
paints. No SDL, no window. Scenarios are deterministic. Exit code 1 if any
scenario fails.";

const CHECK_HELP: &str = "\
levelgen check — the fast authoring loop (drift + validate + playtest)

usage:
  levelgen check [--fast] [--out DIR]

  --fast    skip the playtest stage (drift + validate only)
  --out DIR level directory to inspect (default <repo>/levels)

Runs, in order:
  1. generate --check   levels/ must match the generator byte-for-byte
  2. validate           schema + engine loader on every level
  3. playtest           headless win/lose verification (skipped with --fast)

Exit code 1 if any stage fails. This is what `make levels-check` runs.";

const SHOW_HELP: &str = "\
levelgen show — summarize level files (optionally with a terrain map)

usage:
  levelgen show [--file PATH]... [--ascii]

  --file PATH  show this file (repeatable); with no --file, every
               levels/*.json is shown
  --ascii      draw a downsampled ASCII map of the terrain with zone
               outlines (5x5 cells per character, top = y max)

No simulation is run — show parses the JSON and decodes the RLE terrain
only, so it is the fastest way to eyeball a level.";

const HELP_HELP: &str = "\
levelgen help — show usage

usage:
  levelgen help              the main help
  levelgen help <command>    one command's help (generate, validate,
                             playtest, check, show)";

/// Fail with a clean message (exit code 1). Used for runtime errors — never
/// panic on expected failure modes like a missing file or a bad path.
fn fail(msg: &str) -> ! {
    eprintln!("levelgen: {}", msg);
    std::process::exit(1);
}

/// Fail with a usage message (exit code 2).
fn usage(msg: &str) -> ! {
    eprintln!("levelgen: {}", msg);
    eprintln!("run 'levelgen help' for usage");
    std::process::exit(2);
}

/// Walk up from the CWD to the powder repo root (the dir holding
/// `docs/game-plan.md` and `src/lib.rs`).
pub fn find_repo_root() -> PathBuf {
    let mut dir = std::env::current_dir()
        .unwrap_or_else(|e| fail(&format!("cannot read current dir: {}", e)));
    loop {
        if dir.join("docs").join("game-plan.md").exists() && dir.join("src").join("lib.rs").exists()
        {
            return dir;
        }
        if !dir.pop() {
            fail(
                "could not find the powder repo root walking up from the current dir \
                 (looked for docs/game-plan.md + src/lib.rs) — run levelgen from inside \
                 the powder repo",
            );
        }
    }
}

/// Pretty path for messages: relative to the repo root when possible.
fn display_path(p: &Path) -> String {
    let text = p.display().to_string().replace('\\', "/");
    let root = find_repo_root();
    if let Ok(rel) = p.strip_prefix(&root) {
        return rel.display().to_string().replace('\\', "/");
    }
    text
}

/// Every `*.json` in `dir`, sorted; clean error when the dir is missing.
fn level_files_in(dir: &Path) -> Vec<PathBuf> {
    let rd = std::fs::read_dir(dir).unwrap_or_else(|e| {
        fail(&format!(
            "cannot read {} ({}) — run `levelgen generate` first",
            dir.display(),
            e
        ))
    });
    let mut v: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "json").unwrap_or(false))
        .collect();
    v.sort();
    v
}

/// The numeric prefix of a level file name ("02-the-grove.json" → 2).
fn level_index(path: &Path) -> Option<usize> {
    path.file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.split('-').next())
        .and_then(|s| s.parse::<usize>().ok())
}

/// Value of a `--flag VALUE` pair; usage error when the value is missing.
fn opt_value(args: &[String], flag: &str) -> Option<String> {
    match args.iter().position(|a| a == flag) {
        Some(i) => match args.get(i + 1) {
            Some(v) if !v.starts_with('-') => Some(v.clone()),
            _ => usage(&format!("{} requires a value (e.g. {} PATH)", flag, flag)),
        },
        None => None,
    }
}

/// All values of a repeatable `--flag VALUE` flag.
fn opt_values(args: &[String], flag: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            match args.get(i + 1) {
                Some(v) if !v.starts_with('-') => {
                    out.push(v.clone());
                    i += 2;
                    continue;
                }
                _ => usage(&format!("{} requires a value (e.g. {} PATH)", flag, flag)),
            }
        }
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// generate
// ---------------------------------------------------------------------------

fn cmd_generate(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        help(Some("generate"));
        return 0;
    }
    let check_only = args.iter().any(|a| a == "--check");
    let out_dir = match opt_value(args, "--out") {
        Some(d) => PathBuf::from(d),
        None => find_repo_root().join("levels"),
    };
    if !check_only {
        std::fs::create_dir_all(&out_dir)
            .unwrap_or_else(|e| fail(&format!("cannot create {}: {}", out_dir.display(), e)));
    }

    let built = levels::build_all();
    if built.len() != LEVEL_FILENAMES.len() {
        fail(&format!(
            "internal error: {} levels built but {} file names declared",
            built.len(),
            LEVEL_FILENAMES.len()
        ));
    }

    let mut drifted: Vec<String> = Vec::new();
    for (fname, level) in LEVEL_FILENAMES.iter().zip(built.iter()) {
        let json = serde_json::to_string_pretty(level)
            .unwrap_or_else(|e| fail(&format!("cannot serialize {}: {}", fname, e)));
        let content = format!("{}\n", json);
        let path = out_dir.join(fname);
        let runs = match &level.terrain {
            level::Terrain::Rle(r) => r.len(),
        };
        if check_only {
            match std::fs::read_to_string(&path) {
                Ok(existing) if existing == content => {
                    println!("in sync: {}", display_path(&path));
                }
                Ok(_) => {
                    drifted.push(fname.to_string());
                    println!(
                        "DRIFT:   {} — differs from the generator",
                        display_path(&path)
                    );
                }
                Err(_) => {
                    drifted.push(fname.to_string());
                    println!("MISSING: {} — not on disk", display_path(&path));
                }
            }
            let _ = runs;
        } else {
            std::fs::write(&path, &content)
                .unwrap_or_else(|e| fail(&format!("cannot write {}: {}", path.display(), e)));
            println!(
                "wrote {} ({} bytes, {} RLE runs) — {}",
                display_path(&path),
                json.len(),
                runs,
                levels::summarize(level)
            );
        }
    }

    // Files in the dir the generator does not produce: worth a note, not an
    // error — they may be hand-authored work in progress.
    if out_dir.is_dir() {
        let extra: Vec<String> = level_files_in(&out_dir)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .filter(|n| !LEVEL_FILENAMES.contains(&n.as_str()))
            .collect();
        if !extra.is_empty() {
            println!(
                "note: level file(s) not produced by the generator: {}",
                extra.join(", ")
            );
        }
    }

    if check_only {
        if drifted.is_empty() {
            println!(
                "generate --check: OK — {} level(s) in sync with the generator",
                LEVEL_FILENAMES.len()
            );
            0
        } else {
            eprintln!(
                "generate --check: FAILED — {} level(s) out of sync ({}); \
                 run `levelgen generate` to refresh",
                drifted.len(),
                drifted.join(", ")
            );
            1
        }
    } else {
        println!(
            "\ngenerated {} levels into {}",
            LEVEL_FILENAMES.len(),
            out_dir.display()
        );
        0
    }
}

// ---------------------------------------------------------------------------
// validate
// ---------------------------------------------------------------------------

fn cmd_validate(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        help(Some("validate"));
        return 0;
    }
    let files: Vec<PathBuf> = {
        let explicit = opt_values(args, "--file");
        if explicit.is_empty() {
            level_files_in(&find_repo_root().join("levels"))
        } else {
            explicit.into_iter().map(PathBuf::from).collect()
        }
    };
    if files.is_empty() {
        fail("no level JSONs found — run `levelgen generate` first");
    }

    let start = Instant::now();
    println!("validate: {} level file(s)", files.len());
    let mut report = level::ValidationReport::default();
    let mut parsed = 0;
    let mut failed_files = 0;
    for path in &files {
        let rel = display_path(path);
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                failed_files += 1;
                report.errors.push(format!("{}: cannot read: {}", rel, e));
                println!("  FAIL  {} — cannot read", rel);
                continue;
            }
        };
        let file_errors_before = report.errors.len();
        // 1. Authoring-side schema check (star ordering, palette sanity, …).
        match serde_json::from_str::<LevelFile>(&text) {
            Ok(level) => {
                parsed += 1;
                let mut r = validate(&level, &rel);
                report.errors.append(&mut r.errors);
                report.warnings.append(&mut r.warnings);
            }
            Err(e) => report
                .errors
                .push(format!("{}: does not parse: {}", rel, e)),
        }
        // 2. Engine round-trip: the exact loader the game uses —
        //    size, exact RLE coverage, zone ids, goal↔zone references.
        match powder::game::levels::load_level(path) {
            Ok(engine_level) => {
                if report.errors.len() == file_errors_before {
                    println!("  OK    {} — {} (engine loader OK)", rel, engine_level.name);
                }
            }
            Err(e) => report
                .errors
                .push(format!("{}: engine loader rejected: {}", rel, e)),
        }
        if report.errors.len() > file_errors_before {
            failed_files += 1;
            println!("  FAIL  {}", rel);
        }
    }

    for w in &report.warnings {
        println!("warning: {}", w);
    }
    for e in &report.errors {
        eprintln!("error: {}", e);
    }
    let elapsed = start.elapsed().as_secs_f64();
    if report.ok() && parsed > 0 {
        println!(
            "validate: OK — {} level(s), {} warning(s) ({:.1}s)",
            parsed,
            report.warnings.len(),
            elapsed
        );
        0
    } else {
        eprintln!(
            "validate: FAILED — {} error(s), {} warning(s), {} file(s) failed",
            report.errors.len(),
            report.warnings.len(),
            failed_files
        );
        1
    }
}

// ---------------------------------------------------------------------------
// check — the fast authoring loop
// ---------------------------------------------------------------------------

fn cmd_check(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        help(Some("check"));
        return 0;
    }
    let fast = args.iter().any(|a| a == "--fast");
    let start = Instant::now();
    let stages_total = if fast { 2 } else { 3 };
    let mut stage = 0u32;
    let mut failed: Vec<&str> = Vec::new();

    stage += 1;
    println!("== check {}/{}: generator drift ==", stage, stages_total);
    let mut gen_args = vec!["--check".to_string()];
    if let Some(out) = opt_value(args, "--out") {
        gen_args.push("--out".to_string());
        gen_args.push(out);
    }
    if cmd_generate(&gen_args) != 0 {
        failed.push("drift");
    }

    stage += 1;
    println!("\n== check {}/{}: validate ==", stage, stages_total);
    let mut val_args: Vec<String> = Vec::new();
    for f in opt_values(args, "--file") {
        val_args.push("--file".to_string());
        val_args.push(f);
    }
    if let Some(out) = opt_value(args, "--out") {
        // `check --out DIR` validates the levels in DIR (validate has no
        // --dir flag; route through explicit --file for each level there).
        let dir = PathBuf::from(&out);
        if dir.is_dir() {
            for p in level_files_in(&dir) {
                val_args.push("--file".to_string());
                val_args.push(p.display().to_string());
            }
        }
    }
    if cmd_validate(&val_args) != 0 {
        failed.push("validate");
    }

    if !fast {
        stage += 1;
        println!("\n== check {}/{}: playtest ==", stage, stages_total);
        if playtest::run(&["playtest".to_string()]) != 0 {
            failed.push("playtest");
        }
    }

    let elapsed = start.elapsed().as_secs_f64();
    if failed.is_empty() {
        println!(
            "\ncheck: OK — levels in sync, all valid{} ({:.1}s)",
            if fast { "" } else { ", playtest passed" },
            elapsed
        );
        0
    } else {
        eprintln!(
            "\ncheck: FAILED — {} failed ({:.1}s); see the errors above",
            failed.join(", "),
            elapsed
        );
        1
    }
}

// ---------------------------------------------------------------------------
// show
// ---------------------------------------------------------------------------

fn cmd_show(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        help(Some("show"));
        return 0;
    }
    let ascii = args.iter().any(|a| a == "--ascii");
    let files: Vec<PathBuf> = {
        let explicit = opt_values(args, "--file");
        if explicit.is_empty() {
            level_files_in(&find_repo_root().join("levels"))
        } else {
            explicit.into_iter().map(PathBuf::from).collect()
        }
    };
    if files.is_empty() {
        fail("no level JSONs found — run `levelgen generate` first");
    }

    for path in &files {
        let rel = display_path(path);
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| fail(&format!("cannot read {}: {}", rel, e)));
        let level: LevelFile = serde_json::from_str(&text)
            .unwrap_or_else(|e| fail(&format!("{}: does not parse: {}", rel, e)));
        println!("{} — \"{}\"", rel, level.name);
        println!(
            "  chapter {} · seed {} · size {}x{} cells",
            level.chapter, level.seed, level.size[0], level.size[1]
        );
        println!("  goal:      {}", describe_goal(&level.goal));
        if level.zones.is_empty() {
            println!("  zones:     (none)");
        } else {
            let zones: Vec<String> = level
                .zones
                .iter()
                .map(|z| format!("{} ({},{}) {}x{}", z.id, z.x, z.y, z.w, z.h))
                .collect();
            println!("  zones:     {}", zones.join(", "));
        }
        if level.palette.is_empty() {
            println!("  palette:   (none — observation only)");
        } else {
            let pal: Vec<String> = level
                .palette
                .iter()
                .map(|p| format!("{}×{}", p.element, p.quota))
                .collect();
            println!("  palette:   {}", pal.join(", "));
        }
        println!(
            "  par:       {} ticks · stars {} / {} / {}",
            level.par_ticks, level.stars.one, level.stars.two, level.stars.three
        );
        match &level.terrain {
            level::Terrain::Rle(runs) => {
                let cells = level::decode_rle(&level)
                    .unwrap_or_else(|e| fail(&format!("{}: terrain: {}", rel, e)));
                let mut counts: Vec<String> = Vec::new();
                for name in level::LEVEL_ELEMENTS {
                    let t = level::element_from_name(name).unwrap();
                    let n = cells.iter().filter(|c| **c == t).count();
                    if n > 0 {
                        counts.push(format!("{}={}", name, n));
                    }
                }
                println!(
                    "  terrain:   {} RLE runs — {}",
                    runs.len(),
                    counts.join(" ")
                );
            }
        }
        if ascii {
            match level::decode_rle(&level) {
                Ok(cells) => {
                    println!("{}", ascii_preview(&level, &cells));
                }
                Err(e) => println!("  (no map: terrain does not decode: {})", e),
            }
        }
        println!();
    }
    0
}

fn describe_goal(goal: &level::Goal) -> String {
    match goal {
        level::Goal::ZoneFill {
            zone,
            element,
            need,
        } => format!(
            "ZoneFill — {} cells of {} in zone '{}'",
            need, element, zone
        ),
        level::Goal::KeepAlive {
            protect,
            min_count,
            until_tick,
        } => format!(
            "KeepAlive — keep >= {} {} alive until tick {}",
            min_count, protect, until_tick
        ),
        level::Goal::EraseAll { element } => {
            format!("EraseAll — every {} cell gone", element)
        }
        level::Goal::Contain {
            element,
            zone,
            until_tick,
        } => format!(
            "Contain — no {} in zone '{}' for {} ticks",
            element, zone, until_tick
        ),
        level::Goal::GrowTo { element, need } => {
            format!("GrowTo — at least {} {} cells grown", need, element)
        }
        level::Goal::Transform { target, need } => {
            format!("Transform — at least {} {} cells created", need, target)
        }
    }
}

/// Downsampled ASCII map: BLOCK x BLOCK cells per character, most common
/// non-Air element wins each block, zone rects outlined. Top row = y max.
fn ascii_preview(level: &LevelFile, cells: &[powder::map::ParticalType]) -> String {
    use powder::map::ParticalType;
    const BLOCK: usize = 5;
    let (w, h) = (level.size[0] as usize, level.size[1] as usize);
    let cols = w.div_ceil(BLOCK);
    let rows = h.div_ceil(BLOCK);

    let char_of = |t: &ParticalType| match t {
        ParticalType::Rock => '#',
        ParticalType::Sand => '.',
        ParticalType::Water => '~',
        ParticalType::Wood => 'T',
        ParticalType::Fire => '*',
        ParticalType::Smoke => '%',
        ParticalType::Oil => 'o',
        ParticalType::Gunpowder => 'g',
        ParticalType::Lava => 'L',
        ParticalType::Acid => 'A',
        ParticalType::Plant => 'P',
        ParticalType::Air => ' ',
    };

    // Terrain: dominant non-Air element per block (fixed element order keeps
    // ties deterministic).
    let mut grid = vec![' '; cols * rows];
    for by in 0..rows {
        for bx in 0..cols {
            let mut best: Option<(usize, char)> = None;
            for name in level::LEVEL_ELEMENTS {
                if name == "Air" {
                    continue;
                }
                let t = level::element_from_name(name).unwrap();
                let mut n = 0usize;
                for y in by * BLOCK..((by + 1) * BLOCK).min(h) {
                    for x in bx * BLOCK..((bx + 1) * BLOCK).min(w) {
                        if cells[y * w + x] == t {
                            n += 1;
                        }
                    }
                }
                if n > 0 && best.map(|(bn, _)| n > bn).unwrap_or(true) {
                    best = Some((n, char_of(&t)));
                }
            }
            if let Some((_, c)) = best {
                grid[by * cols + bx] = c;
            }
        }
    }

    // Zone outlines (+ the zone id on the top border when it fits).
    for z in &level.zones {
        if z.w <= 0 || z.h <= 0 {
            continue;
        }
        if z.x + z.w <= 0 || z.y + z.h <= 0 || z.x >= w as i32 || z.y >= h as i32 {
            continue; // entirely outside the world — validate flags it
        }
        // Clamp the rect into the world: a partially-outside zone still draws.
        let zx0 = z.x.max(0).min(w as i32 - 1);
        let zx1 = (z.x + z.w - 1).max(0).min(w as i32 - 1);
        let zy0 = z.y.max(0).min(h as i32 - 1);
        let zy1 = (z.y + z.h - 1).max(0).min(h as i32 - 1);
        if zx1 < zx0 || zy1 < zy0 {
            continue;
        }
        let bx0 = (zx0 as usize) / BLOCK;
        let bx1 = (zx1 as usize) / BLOCK;
        // Display row of a world y (y up): row = (h - 1 - y) / BLOCK.
        let rt = (h - 1 - zy1 as usize) / BLOCK;
        let rb = (h - 1 - zy0 as usize) / BLOCK;
        if bx0 == bx1 && rt == rb {
            grid[rt * cols + bx0] = '*';
            continue;
        }
        for bx in bx0..=bx1 {
            grid[rt * cols + bx] = '-';
            grid[rb * cols + bx] = '-';
        }
        for by in rt..=rb {
            grid[by * cols + bx0] = '|';
            grid[by * cols + bx1] = '|';
        }
        grid[rt * cols + bx0] = '+';
        grid[rt * cols + bx1] = '+';
        grid[rb * cols + bx0] = '+';
        grid[rb * cols + bx1] = '+';
        // Zone id along the top border, if it fits.
        let label: Vec<char> = z.id.chars().take(bx1 - bx0 - 1).collect();
        if label.len() >= 2 {
            for (i, c) in label.into_iter().enumerate() {
                grid[rt * cols + bx0 + 1 + i] = c;
            }
        }
    }

    let mut out = String::new();
    out.push_str(&format!(
        "  map: {}x{} world, {}x{} cells per char (top = y max)\n",
        w, h, BLOCK, BLOCK
    ));
    for by in 0..rows {
        out.push_str("  ");
        out.push_str(&grid[by * cols..(by + 1) * cols].iter().collect::<String>());
        out.push('\n');
    }
    out.push_str(
        "  legend: # Rock  . Sand  ~ Water  T Wood  * Fire  % Smoke  o Oil  g Gunpowder  L Lava  A Acid  P Plant  (space) Air  [+---+] zone\n",
    );
    out
}
