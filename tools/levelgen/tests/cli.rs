//! End-to-end CLI tests: run the built `levelgen` binary the way a developer
//! (or CI) would. These gate the shipped `levels/` directory — every level
//! must validate, the generator must stay in sync with it, and the CLI's
//! usage/error contracts must hold.

use std::path::PathBuf;
use std::process::Command;

fn levelgen() -> Command {
    // Cargo runs tests with the CWD at the package root (tools/levelgen),
    // from which `find_repo_root` walks up to the powder repo.
    Command::new(env!("CARGO_BIN_EXE_levelgen"))
}

fn run(args: &[&str]) -> (bool, String, String) {
    let out = levelgen()
        .args(args)
        .output()
        .expect("failed to run levelgen");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn repo_levels_dir() -> PathBuf {
    let mut dir = std::env::current_dir().unwrap();
    loop {
        if dir.join("levels").is_dir() && dir.join("src").join("lib.rs").exists() {
            return dir.join("levels");
        }
        if !dir.pop() {
            panic!(
                "could not find the powder repo root from {:?}",
                std::env::current_dir()
            );
        }
    }
}

#[test]
fn validate_passes_on_shipped_levels() {
    let (ok, stdout, stderr) = run(&["validate"]);
    assert!(ok, "validate failed:\n{}\n{}", stdout, stderr);
    assert!(stdout.contains("validate: OK"), "{}", stdout);
    for name in [
        "01-first-rain.json",
        "02-the-grove.json",
        "03-pyre.json",
        "04-the-dam.json",
    ] {
        assert!(stdout.contains(name), "missing {} in:\n{}", name, stdout);
    }
}

#[test]
fn generate_check_reports_levels_in_sync() {
    let (ok, stdout, stderr) = run(&["generate", "--check"]);
    assert!(ok, "generate --check failed:\n{}\n{}", stdout, stderr);
    assert!(stdout.contains("in sync with the generator"), "{}", stdout);
}

#[test]
fn show_lists_every_shipped_level() {
    let (ok, stdout, stderr) = run(&["show"]);
    assert!(ok, "show failed:\n{}\n{}", stdout, stderr);
    for name in ["First Rain", "The Grove", "Pyre", "The Dam"] {
        assert!(stdout.contains(name), "missing {} in:\n{}", name, stdout);
    }
}

#[test]
fn show_ascii_draws_a_map() {
    let level_path = repo_levels_dir()
        .join("01-first-rain.json")
        .to_string_lossy()
        .to_string();
    let (ok, stdout, stderr) = run(&["show", "--file", &level_path, "--ascii"]);
    assert!(ok, "show --ascii failed:\n{}\n{}", stdout, stderr);
    assert!(stdout.contains("map:"), "{}", stdout);
    assert!(stdout.contains("legend:"), "{}", stdout);
    // The outlet zone must be outlined on the map.
    assert!(stdout.contains("outlet"), "{}", stdout);
}

#[test]
fn validate_rejects_a_broken_level() {
    let dir = std::env::temp_dir();
    let path = dir.join("levelgen-test-bad-level.json");
    std::fs::write(
        &path,
        r#"{
  "name": "Broken",
  "chapter": 1,
  "size": [4, 3],
  "seed": 1,
  "terrain": { "Rle": [["Rock", 12]] },
  "zones": [],
  "goal": { "ZoneFill": { "zone": "missing", "element": "Water", "need": 1 } },
  "palette": [],
  "par_ticks": 10,
  "stars": { "one": 100, "two": 200, "three": 300 }
}"#,
    )
    .unwrap();
    let path_str = path.to_string_lossy().to_string();
    let (ok, _stdout, stderr) = run(&["validate", "--file", &path_str]);
    std::fs::remove_file(&path).ok();
    assert!(!ok, "validate accepted a broken level");
    assert!(stderr.contains("unknown zone 'missing'"), "{}", stderr);
    assert!(stderr.contains("one > two > three"), "{}", stderr);
}

#[test]
fn generate_check_detects_drift() {
    let dir = std::env::temp_dir().join("levelgen-test-drift");
    std::fs::create_dir_all(&dir).unwrap();
    // Write a level that differs from the generator's output.
    std::fs::write(dir.join("01-first-rain.json"), "{}\n").unwrap();
    let dir_str = dir.to_string_lossy().to_string();
    let (ok, stdout, stderr) = run(&["generate", "--check", "--out", &dir_str]);
    std::fs::remove_dir_all(&dir).ok();
    assert!(!ok, "generate --check accepted a drifted level");
    assert!(
        stdout.contains("DRIFT") || stdout.contains("MISSING"),
        "{}",
        stdout
    );
    assert!(stderr.contains("out of sync"), "{}", stderr);
}

#[test]
fn unknown_subcommand_is_a_usage_error() {
    let (ok, _stdout, stderr) = run(&["validte"]); // typo
    assert!(!ok, "unknown subcommand must fail");
    assert!(stderr.contains("unknown subcommand"), "{}", stderr);
    assert!(stderr.contains("did you mean 'validate'"), "{}", stderr);
    // Exit code 2 distinguishes usage errors from validation failures.
    let out = levelgen().arg("validte").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn playtest_level_filter_that_matches_nothing_is_a_usage_error() {
    let (ok, _stdout, stderr) = run(&["playtest", "--level", "99"]);
    assert!(!ok, "a bogus --level must not pass silently");
    assert!(stderr.contains("no level matches --level 99"), "{}", stderr);
    assert!(stderr.contains("available: 1, 2, 3, 4"), "{}", stderr);
}

#[test]
fn help_goes_to_stdout_and_lists_commands() {
    let (ok, stdout, _stderr) = run(&["help"]);
    assert!(ok);
    for cmd in ["generate", "validate", "playtest", "check", "show", "help"] {
        assert!(stdout.contains(cmd), "help missing '{}':\n{}", cmd, stdout);
    }
}

#[test]
fn check_runs_the_full_fast_loop() {
    // check = drift + validate + playtest. Playtest is deterministic and
    // sub-second, so this is safe in tests; it is the exact gate CI wants.
    let (ok, stdout, stderr) = run(&["check"]);
    assert!(ok, "check failed:\n{}\n{}", stdout, stderr);
    assert!(stdout.contains("check: OK"), "{}", stdout);
    assert!(stdout.contains("generator drift"), "{}", stdout);
    assert!(stdout.contains("playtest"), "{}", stdout);
}

#[test]
fn shipped_levels_directory_exists() {
    // Sanity gate: if levels/ disappears, every other test fails confusingly.
    assert!(repo_levels_dir().is_dir());
}
