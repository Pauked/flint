//! End-to-end tests for `--config`, demo mode and `preview-email`, run
//! against the built binary and the invented archive in `demo/archive`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const DEMO_CONFIG: &str = "environment = \"demo\"\n";

/// A fresh, empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("flint-test-{}-{n}", std::process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn demo_archive() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("demo/archive")
}

/// Write `contents` as `flint.toml` in a new data dir.
fn config_in(contents: &str) -> std::io::Result<(TempDir, PathBuf)> {
    let dir = TempDir::new()?;
    let path = dir.path().join("flint.toml");
    fs::write(&path, contents)?;
    Ok((dir, path))
}

/// Run flint with `HOME` pointed at `home`, so a stray read or write of
/// `~/.config/flint` shows up there rather than in the real home.
fn flint(home: &Path, args: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_flint"))
        .args(args)
        .env("HOME", home)
        .output()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn demo_sync(config: &Path, home: &Path, out: &Path) -> std::io::Result<Output> {
    flint(
        home,
        &[
            "--config",
            &config.to_string_lossy(),
            "sync",
            "--use-archive",
            &demo_archive().to_string_lossy(),
            "--all",
            "--output-dir",
            &out.to_string_lossy(),
        ],
    )
}

fn preview(config: &Path, home: &Path, out: &Path) -> std::io::Result<Output> {
    flint(
        home,
        &[
            "--config",
            &config.to_string_lossy(),
            "preview-email",
            "--use-archive",
            &demo_archive().to_string_lossy(),
            "--out",
            &out.to_string_lossy(),
        ],
    )
}

/// Every file in `dir`, sorted by name, with its bytes.
fn read_all(dir: &Path) -> std::io::Result<Vec<(String, Vec<u8>)>> {
    let mut files = fs::read_dir(dir)?
        .map(|entry| {
            let entry = entry?;
            Ok((
                entry.file_name().to_string_lossy().into_owned(),
                fs::read(entry.path())?,
            ))
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort();
    Ok(files)
}

fn assert_refused(output: &Output, expected: &str) {
    assert!(!output.status.success(), "expected failure: {output:?}");
    let err = stderr(output);
    assert!(err.contains(expected), "stderr was: {err}");
}

// ── --config ────────────────────────────────────────────────────────────

#[test]
fn config_flag_makes_its_folder_the_data_dir() -> TestResult {
    let (data, config) = config_in("keep_logs_days = 7\n")?;
    let home = TempDir::new()?;

    let output = flint(
        home.path(),
        &["--config", &config.to_string_lossy(), "check-config"],
    )?;

    assert!(output.status.success(), "{output:?}");
    let out = stdout(&output);
    assert!(out.contains("Keep logs (days):   7"), "{out}");
    let logs = data.path().canonicalize()?.join("logs");
    assert!(out.contains(&logs.display().to_string()), "{out}");
    Ok(())
}

#[test]
fn check_config_names_the_template_syntax_tera_2_dropped() -> TestResult {
    let (_data, config) = config_in(
        "environment = \"demo\"\n[templates]\nhighlight_template = \"{{ text | addslashes }}\"\n",
    )?;
    let home = TempDir::new()?;

    let output = flint(
        home.path(),
        &["--config", &config.to_string_lossy(), "check-config"],
    )?;

    let out = stdout(&output);
    assert!(out.contains("Unknown filter `addslashes`"), "{out}");
    Ok(())
}

#[test]
fn config_flag_keeps_sync_files_out_of_home() -> TestResult {
    let (data, config) = config_in(DEMO_CONFIG)?;
    let home = TempDir::new()?;
    let notes = TempDir::new()?;

    let output = demo_sync(&config, home.path(), notes.path())?;

    assert!(output.status.success(), "{}", stderr(&output));
    assert!(data.path().join("logs").is_dir());
    assert!(!home.path().join(".config").exists());
    Ok(())
}

#[test]
fn missing_config_file_is_an_error() -> TestResult {
    let home = TempDir::new()?;
    let missing = home.path().join("nope.toml");

    let output = flint(
        home.path(),
        &["--config", &missing.to_string_lossy(), "check-config"],
    )?;

    assert_refused(&output, "nope.toml");
    Ok(())
}

// ── Demo mode refusals ──────────────────────────────────────────────────

#[test]
fn demo_config_with_email_fails_to_load() -> TestResult {
    let (_data, config) = config_in(
        "environment = \"demo\"\n[email]\nto = \"you@example.com\"\nfrom = \"flint@example.com\"\nresend_api_key = \"re_test\"\n",
    )?;
    let home = TempDir::new()?;

    let output = flint(
        home.path(),
        &["--config", &config.to_string_lossy(), "check-config"],
    )?;

    assert_refused(&output, "[email]");
    Ok(())
}

#[test]
fn unknown_environment_fails_to_load() -> TestResult {
    let (_data, config) = config_in("environment = \"staging\"\n")?;
    let home = TempDir::new()?;

    let output = flint(
        home.path(),
        &["--config", &config.to_string_lossy(), "check-config"],
    )?;

    assert!(!output.status.success());
    Ok(())
}

#[test]
fn demo_refuses_sync_from_amazon() -> TestResult {
    let (_data, config) = config_in(DEMO_CONFIG)?;
    let home = TempDir::new()?;

    let output = flint(
        home.path(),
        &["--config", &config.to_string_lossy(), "sync", "--all"],
    )?;

    assert_refused(&output, "demo mode");
    assert_refused(&output, "--use-archive");
    Ok(())
}

#[test]
fn demo_refuses_list_from_amazon() -> TestResult {
    let (_data, config) = config_in(DEMO_CONFIG)?;
    let home = TempDir::new()?;

    let output = flint(
        home.path(),
        &["--config", &config.to_string_lossy(), "list"],
    )?;

    assert_refused(&output, "demo mode");
    Ok(())
}

#[test]
fn demo_refuses_login() -> TestResult {
    let (_data, config) = config_in(DEMO_CONFIG)?;
    let home = TempDir::new()?;

    let output = flint(
        home.path(),
        &["--config", &config.to_string_lossy(), "login"],
    )?;

    assert_refused(&output, "demo mode");
    Ok(())
}

#[test]
fn demo_refuses_resync_from_amazon() -> TestResult {
    let (data, config) = config_in(DEMO_CONFIG)?;
    let home = TempDir::new()?;
    let note = data.path().join("note.md");
    fs::write(&note, "---\nkindle-asin: BXDEMO0001\n---\n")?;

    let output = flint(
        home.path(),
        &[
            "--config",
            &config.to_string_lossy(),
            "resync",
            &note.to_string_lossy(),
        ],
    )?;

    assert_refused(&output, "demo mode");
    Ok(())
}

#[test]
fn demo_refuses_email_and_save_archive_on_sync() -> TestResult {
    let (data, config) = config_in(DEMO_CONFIG)?;
    let home = TempDir::new()?;
    let archive = demo_archive();
    let config = config.to_string_lossy();
    let archive = archive.to_string_lossy();
    let saved = data.path().join("saved");

    let email = flint(
        home.path(),
        &[
            "--config",
            &config,
            "sync",
            "--use-archive",
            &archive,
            "--email",
        ],
    )?;
    let save = flint(
        home.path(),
        &[
            "--config",
            &config,
            "sync",
            "--use-archive",
            &archive,
            "--save-archive",
            &saved.to_string_lossy(),
        ],
    )?;

    assert_refused(&email, "--email");
    assert_refused(&save, "--save-archive");
    assert!(!saved.exists());
    Ok(())
}

// ── Demo sync ───────────────────────────────────────────────────────────

#[test]
fn demo_sync_writes_a_note_per_book_with_the_pinned_time() -> TestResult {
    let (_data, config) = config_in(DEMO_CONFIG)?;
    let home = TempDir::new()?;
    let notes = TempDir::new()?;

    let output = demo_sync(&config, home.path(), notes.path())?;

    assert!(output.status.success(), "{}", stderr(&output));
    let files = read_all(notes.path())?;
    assert_eq!(
        files.len(),
        4,
        "{:?}",
        files.iter().map(|f| &f.0).collect::<Vec<_>>()
    );
    for (name, bytes) in &files {
        let text = String::from_utf8_lossy(bytes);
        assert!(
            text.contains("flint-last-sync-date: '2026-11-01T09:00'"),
            "{name}: {text}"
        );
        assert!(text.contains("^ref-"), "{name} has no block refs");
    }
    Ok(())
}

#[test]
fn two_demo_syncs_give_identical_notes() -> TestResult {
    let (_data, config) = config_in(DEMO_CONFIG)?;
    let home = TempDir::new()?;
    let first = TempDir::new()?;
    let second = TempDir::new()?;

    let a = demo_sync(&config, home.path(), first.path())?;
    let b = demo_sync(&config, home.path(), second.path())?;

    assert!(a.status.success() && b.status.success());
    assert_eq!(read_all(first.path())?, read_all(second.path())?);
    Ok(())
}

// ── preview-email ───────────────────────────────────────────────────────

#[test]
fn preview_email_refuses_outside_demo_mode() -> TestResult {
    let (data, config) = config_in("")?;
    let home = TempDir::new()?;
    let out = data.path().join("email.html");

    let output = preview(&config, home.path(), &out)?;

    assert_refused(&output, "environment = \"demo\"");
    assert!(!out.exists());
    Ok(())
}

#[test]
fn preview_email_writes_the_sync_report() -> TestResult {
    let (data, config) = config_in(DEMO_CONFIG)?;
    let home = TempDir::new()?;
    let out = data.path().join("email.html");

    let output = preview(&config, home.path(), &out)?;

    assert!(output.status.success(), "{}", stderr(&output));
    let html = fs::read_to_string(&out)?;
    assert!(html.contains("SYNC COMPLETE"), "{html}");
    assert!(html.contains("2026-11-01 09:00"), "{html}");
    assert!(html.contains("The Lighthouse Ledger"), "{html}");
    assert!(!html.contains("Log:"), "log path should be omitted");
    assert!(
        !data.path().join(".preview-email").exists(),
        "scratch dir left behind"
    );
    Ok(())
}

#[test]
fn preview_email_gives_the_same_bytes_twice() -> TestResult {
    let (data, config) = config_in(DEMO_CONFIG)?;
    let home = TempDir::new()?;
    let first = data.path().join("first.html");
    let second = data.path().join("second.html");

    let a = preview(&config, home.path(), &first)?;
    let b = preview(&config, home.path(), &second)?;

    assert!(a.status.success() && b.status.success());
    assert_eq!(fs::read(first)?, fs::read(second)?);
    Ok(())
}
