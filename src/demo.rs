//! Demo mode (`environment = "demo"`): no Chrome, no network, and a pinned
//! clock so the notes and the email preview repeat byte for byte.

use std::fs;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

use crate::config::{self, Config};
use crate::email::{self, BookSyncResult, SyncReport};
use crate::renderer::RenderOptions;
use crate::scraper::Archive;
use crate::{Commands, SyncRun};

/// Scratch folder (in the data dir) that `preview-email` syncs into.
const PREVIEW_SCRATCH: &str = ".preview-email";

/// The time a demo sync claims to run at.
pub const DEMO_TIME: NaiveDateTime = match (
    NaiveDate::from_ymd_opt(2026, 11, 1),
    NaiveTime::from_hms_opt(9, 0, 0),
) {
    (Some(date), Some(time)) => NaiveDateTime::new(date, time),
    _ => NaiveDateTime::MIN,
};

/// What a demo run reports as the fixed cost of loading the book list.
const DEMO_OVERHEAD: Duration = Duration::from_millis(1500);

/// A plausible, fixed time to sync a book with `highlights` highlights.
pub fn book_duration(highlights: usize) -> Duration {
    Duration::from_millis(300 + 100 * highlights as u64)
}

/// Replace a report's clock readings and log path with fixed values.
pub fn pin_report(report: SyncReport) -> SyncReport {
    let books: Vec<BookSyncResult> = report
        .books
        .into_iter()
        .map(|book| BookSyncResult {
            duration: book_duration(book.highlight_count),
            ..book
        })
        .collect();
    let duration = DEMO_OVERHEAD + books.iter().map(|b| b.duration).sum::<Duration>();
    SyncReport {
        start_time: DEMO_TIME,
        duration,
        books,
        log_file: None,
        ..report
    }
}

/// Sync `archive_dir` into a scratch folder, build the sync report email as
/// `sync --email` would, pin its clock, and write the HTML to `out` without
/// sending it. Returns the subject line. Demo mode only.
pub fn preview_email(
    config: &Config,
    data_dir: &Path,
    archive_dir: &Path,
    out: &Path,
) -> Result<String> {
    if !config.is_demo() {
        anyhow::bail!("preview-email only runs with environment = \"demo\" in the config");
    }

    let scratch = data_dir.join(PREVIEW_SCRATCH);
    remove_scratch(&scratch)?;

    let archive = Archive::new(archive_dir);
    let render_options = RenderOptions::from_config(config);
    let run = SyncRun {
        region: config::get_region(config.region_name())?,
        output_dir: &scratch,
        download_metadata: config.download_metadata(),
        render_options: &render_options,
        use_arc: Some(&archive),
        save_arc: None,
        sync_all: true,
        specific_asin: None,
    };
    let result = crate::run_sync(config, data_dir, &run);
    remove_scratch(&scratch)?;
    let outcome = result.context("Demo sync for the email preview failed")?;

    let report = pin_report(crate::build_report(
        &Ok(outcome),
        Duration::ZERO,
        DEMO_TIME,
        None,
        run.mode(),
    ));
    fs::write(out, email::generate_html(&report))
        .with_context(|| format!("Failed to write {}", out.display()))?;
    Ok(email::generate_subject(&report))
}

fn remove_scratch(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("Failed to remove {}", dir.display()))
        }
        _ => Ok(()),
    }
}

/// In demo mode, refuse any command that would launch Chrome, reach Amazon
/// or send email. Every other command, and every command outside demo mode,
/// passes.
pub fn check_command(config: &Config, command: &Commands) -> Result<()> {
    if !config.is_demo() {
        return Ok(());
    }
    let reason = match command {
        Commands::Login { .. } => "`login` opens Chrome",
        Commands::Sync { email: true, .. } => "`--email` sends email",
        Commands::Sync {
            save_archive: Some(_),
            ..
        }
        | Commands::Resync {
            save_archive: Some(_),
            ..
        } => "`--save-archive` fetches from Amazon",
        Commands::Sync {
            use_archive: None, ..
        }
        | Commands::List {
            use_archive: None, ..
        }
        | Commands::Resync {
            use_archive: None, ..
        } => "this reads from Amazon; pass `--use-archive <dir>`",
        _ => return Ok(()),
    };
    anyhow::bail!("demo mode never launches Chrome or uses the network: {reason}")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::config::Environment;
    use crate::email::{BookSyncStatus, SyncMode, SyncSource};

    fn demo() -> Config {
        Config {
            environment: Environment::Demo,
            ..Config::default()
        }
    }

    fn sync(use_archive: bool, save_archive: bool, email: bool) -> Commands {
        Commands::Sync {
            output_dir: None,
            region: None,
            all: true,
            book: None,
            save_archive: save_archive.then(|| PathBuf::from("saved")),
            use_archive: use_archive.then(|| PathBuf::from("archive")),
            email,
        }
    }

    fn refused(config: &Config, command: &Commands) -> bool {
        check_command(config, command).is_err()
    }

    #[test]
    fn demo_allows_sync_from_an_archive() {
        assert!(!refused(&demo(), &sync(true, false, false)));
    }

    #[test]
    fn demo_refuses_sync_from_amazon() {
        assert!(refused(&demo(), &sync(false, false, false)));
    }

    #[test]
    fn demo_refuses_save_archive_and_email() {
        assert!(refused(&demo(), &sync(true, true, false)));
        assert!(refused(&demo(), &sync(true, false, true)));
    }

    #[test]
    fn demo_refuses_login_and_live_list() {
        assert!(refused(&demo(), &Commands::Login { region: None }));
        assert!(refused(
            &demo(),
            &Commands::List {
                region: None,
                use_archive: None
            }
        ));
    }

    #[test]
    fn demo_allows_local_commands() {
        assert!(!refused(&demo(), &Commands::Logout));
        assert!(!refused(&demo(), &Commands::CheckConfig));
    }

    #[test]
    fn prod_allows_everything() {
        let prod = Config::default();
        assert!(!refused(&prod, &sync(false, true, true)));
        assert!(!refused(&prod, &Commands::Login { region: None }));
    }

    #[test]
    fn pin_report_fixes_time_durations_and_log() {
        let book = |title: &str, count, status| BookSyncResult {
            title: title.to_string(),
            author: "Alex Example".to_string(),
            highlight_count: count,
            duration: Duration::from_millis(12_345),
            status,
        };
        let report = SyncReport {
            synced_count: 2,
            skipped_count: 0,
            total_highlights: 7,
            duration: Duration::from_secs(99),
            start_time: NaiveDateTime::MIN,
            books: vec![
                book("One", 3, BookSyncStatus::Synced),
                book("Two", 4, BookSyncStatus::Synced),
            ],
            error: None,
            log_file: Some(PathBuf::from("/tmp/flint_run.log")),
            mode: SyncMode {
                source: SyncSource::Archive,
                save_archive: false,
                sync_all: true,
                single_book: false,
            },
            session_expired: false,
        };

        let pinned = pin_report(report);

        assert_eq!(pinned.start_time, DEMO_TIME);
        assert_eq!(pinned.log_file, None);
        assert_eq!(pinned.books[0].duration, Duration::from_millis(600));
        assert_eq!(pinned.books[1].duration, Duration::from_millis(700));
        assert_eq!(pinned.duration, Duration::from_millis(2800));
        assert_eq!(pinned.total_highlights, 7);
    }

    #[test]
    fn demo_time_is_the_first_of_november() {
        assert_eq!(DEMO_TIME.to_string(), "2026-11-01 09:00:00");
    }
}
