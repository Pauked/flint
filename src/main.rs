mod auth;
mod config;
mod dates;
mod demo;
mod email;
mod email_retry;
mod log_config;
mod models;
mod renderer;
mod scraper;
mod snippet;
mod sync;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use log::{debug, info, warn};

use crate::models::BookHighlights;
use crate::scraper::Archive;

#[derive(Parser)]
#[command(name = "flint")]
#[command(about = "Sync Kindle highlights to Obsidian")]
#[command(version)]
struct Cli {
    /// Enable verbose logging (-v for debug, -vv for trace)
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    verbose: u8,

    /// Config file to use. Its folder becomes the data directory (session,
    /// sync state, logs) in place of ~/.config/flint or the binary's folder.
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Sync highlights from Amazon Kindle to markdown files
    Sync {
        /// Output directory for markdown files
        #[arg(short, long)]
        output_dir: Option<PathBuf>,

        /// Amazon region (global, india, japan, spain, germany, italy, uk, france, netherlands)
        #[arg(short, long)]
        region: Option<String>,

        /// Sync all books, not just recently updated ones
        #[arg(long)]
        all: bool,

        /// Sync a specific book by ASIN
        #[arg(long)]
        book: Option<String>,

        /// Save raw Amazon HTML to this directory for offline use
        #[arg(long)]
        save_archive: Option<PathBuf>,

        /// Read from a saved archive instead of fetching from Amazon
        #[arg(long)]
        use_archive: Option<PathBuf>,

        /// Send an email report after sync
        #[arg(long)]
        email: bool,
    },

    /// List books in your Kindle library
    List {
        /// Amazon region (global, india, japan, spain, germany, italy, uk, france, netherlands)
        #[arg(short, long)]
        region: Option<String>,

        /// Read from a saved archive instead of fetching from Amazon
        #[arg(long)]
        use_archive: Option<PathBuf>,
    },

    /// Log in to Amazon and save session
    Login {
        /// Amazon region (global, india, japan, spain, germany, italy, uk, france, netherlands)
        #[arg(short, long)]
        region: Option<String>,
    },

    /// Clear saved Amazon session
    Logout,

    /// Validate config and templates
    CheckConfig,

    /// Resync highlights for an existing markdown file
    Resync {
        /// Path to the markdown file to resync
        file: PathBuf,

        /// Amazon region (global, india, japan, spain, germany, italy, uk, france, netherlands)
        #[arg(short, long)]
        region: Option<String>,

        /// Save raw Amazon HTML to this directory for offline use
        #[arg(long)]
        save_archive: Option<PathBuf>,

        /// Read from a saved archive instead of fetching from Amazon
        #[arg(long)]
        use_archive: Option<PathBuf>,
    },

    /// Manage the Obsidian CSS snippet that colours highlights
    Snippet {
        #[command(subcommand)]
        action: SnippetAction,
    },

    /// Write the sync report email for an archive sync to a file, without
    /// sending it (demo mode only)
    PreviewEmail {
        /// Archive to sync from (into a scratch folder that is then removed)
        #[arg(long)]
        use_archive: PathBuf,

        /// HTML file to write
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum SnippetAction {
    /// Install the snippet into your vault and enable it
    Install {
        /// Vault to install into (defaults to the vault containing your output directory)
        #[arg(long)]
        vault: Option<PathBuf>,

        /// Overwrite a snippet you have edited locally
        #[arg(long)]
        force: bool,
    },

    /// Remove the snippet from your vault
    Remove {
        /// Vault to remove from (defaults to the vault containing your output directory)
        #[arg(long)]
        vault: Option<PathBuf>,

        /// Delete a snippet you have edited locally
        #[arg(long)]
        force: bool,
    },

    /// Show whether the snippet is installed and enabled
    Status {
        /// Vault to inspect (defaults to the vault containing your output directory)
        #[arg(long)]
        vault: Option<PathBuf>,
    },
}

/// How this run logs: the console level, and where `-v`'s rolling log goes.
struct Logging {
    handle: log4rs::Handle,
    verbose: u8,
    /// Folder for the rolling `flint.log`; `None` means the system temp dir.
    rolling_dir: Option<PathBuf>,
}

fn main() {
    let cli = Cli::parse();

    if let Err(e) = run(cli) {
        eprintln!("\x1b[31mError: {e:?}\x1b[0m");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let (data_dir, config_file) = match &cli.config {
        Some(path) => {
            let (file, dir) = config::locate_config_file(path)?;
            (dir, Some(file))
        }
        None => (
            config::resolve_data_dir().context("Failed to resolve data directory")?,
            None,
        ),
    };

    // With --config, everything Flint writes stays in the config's folder.
    let rolling_dir = config_file.as_ref().map(|_| data_dir.clone());
    let logging = Logging {
        handle: log_config::init(cli.verbose, rolling_dir.as_deref()),
        verbose: cli.verbose,
        rolling_dir,
    };
    if cli.verbose > 0 {
        let log_dir = logging
            .rolling_dir
            .clone()
            .unwrap_or_else(std::env::temp_dir);
        debug!("Log file: {}", log_dir.join("flint.log").display());
    }
    debug!("Data directory: {}", data_dir.display());

    let config = match &config_file {
        Some(file) => config::Config::load_file(file),
        None => config::Config::load(&data_dir),
    }
    .context("Failed to load config")?;
    demo::check_command(&config, &cli.command)?;
    debug!(
        "Config loaded: region={}, output_dir={}",
        config.region_name(),
        config.output_dir().display()
    );

    match cli.command {
        Commands::List {
            region,
            use_archive,
        } => cmd_list(
            &config,
            &data_dir,
            region.as_deref(),
            use_archive.as_deref(),
        ),
        cmd @ Commands::Sync { .. } => cmd_sync(&config, &data_dir, cmd, &logging),
        Commands::Login { region } => cmd_login(&config, &data_dir, region.as_deref()),
        Commands::Logout => cmd_logout(&data_dir),
        Commands::CheckConfig => cmd_check_config(&config, &data_dir),
        Commands::Resync {
            file,
            region,
            save_archive,
            use_archive,
        } => cmd_resync(
            &config,
            &data_dir,
            &file,
            region.as_deref(),
            save_archive.as_deref(),
            use_archive.as_deref(),
        ),
        Commands::Snippet { action } => cmd_snippet(&config, action),
        Commands::PreviewEmail { use_archive, out } => {
            cmd_preview_email(&config, &data_dir, &use_archive, &out)
        }
    }
}

fn cmd_snippet(config: &config::Config, action: SnippetAction) -> Result<()> {
    let green = "\x1b[32m";
    let yellow = "\x1b[33m";
    let reset = "\x1b[0m";

    match action {
        SnippetAction::Install { vault, force } => {
            let vault = snippet::resolve_vault(vault.as_deref(), &config.output_dir())?;
            match snippet::install(&vault, force)? {
                snippet::InstallOutcome::Installed => {
                    println!(
                        "{green}Installed{reset} {} in {}",
                        snippet::SNIPPET_NAME,
                        vault.display()
                    );
                }
                snippet::InstallOutcome::Updated => {
                    println!(
                        "{green}Updated{reset} {} in {}",
                        snippet::SNIPPET_NAME,
                        vault.display()
                    );
                }
                snippet::InstallOutcome::AlreadyCurrent => {
                    println!(
                        "{} is already up to date in {}",
                        snippet::SNIPPET_NAME,
                        vault.display()
                    );
                }
                snippet::InstallOutcome::RefusedModified => {
                    println!(
                        "{yellow}Skipped:{reset} {} has local edits. Re-run with --force to overwrite.",
                        snippet::SNIPPET_NAME
                    );
                    return Ok(());
                }
            }
            println!(
                "If Obsidian is running, reload it (or toggle the snippet in Settings → Appearance) to pick it up."
            );
        }

        SnippetAction::Remove { vault, force } => {
            let vault = snippet::resolve_vault(vault.as_deref(), &config.output_dir())?;
            match snippet::remove(&vault, force)? {
                snippet::RemoveOutcome::Removed => {
                    println!(
                        "{green}Removed{reset} {} from {}",
                        snippet::SNIPPET_NAME,
                        vault.display()
                    );
                }
                snippet::RemoveOutcome::NotInstalled => {
                    println!(
                        "{} is not installed in {}",
                        snippet::SNIPPET_NAME,
                        vault.display()
                    );
                }
                snippet::RemoveOutcome::RefusedModified => {
                    println!(
                        "{yellow}Skipped:{reset} {} has local edits. Re-run with --force to delete it.",
                        snippet::SNIPPET_NAME
                    );
                }
            }
        }

        SnippetAction::Status { vault } => {
            let vault = snippet::resolve_vault(vault.as_deref(), &config.output_dir())?;
            let status = snippet::status(&vault)?;
            println!("Vault:     {}", vault.display());
            println!("Snippet:   {}", snippet::SNIPPET_NAME);
            println!("Installed: {}", if status.installed { "yes" } else { "no" });
            println!("Enabled:   {}", if status.enabled { "yes" } else { "no" });
            if status.modified {
                println!("{yellow}Locally edited — install/remove will need --force.{reset}");
            }
        }
    }

    Ok(())
}

fn cmd_preview_email(
    config: &config::Config,
    data_dir: &std::path::Path,
    archive: &std::path::Path,
    out: &std::path::Path,
) -> Result<()> {
    let subject = demo::preview_email(config, data_dir, archive, out)?;
    println!(
        "Wrote the sync report email to {} ({subject})",
        out.display()
    );
    Ok(())
}

fn cmd_login(
    config: &config::Config,
    data_dir: &std::path::Path,
    region_override: Option<&str>,
) -> Result<()> {
    let region_name = region_override.unwrap_or(config.region_name());
    let region = config::get_region(region_name)?;
    auth::login_via_chrome(region, data_dir)?;
    Ok(())
}

fn cmd_logout(data_dir: &std::path::Path) -> Result<()> {
    auth::clear_cookies(data_dir)?;
    Ok(())
}

fn cmd_check_config(config: &config::Config, data_dir: &std::path::Path) -> Result<()> {
    let green = "\x1b[32m";
    let red = "\x1b[31m";
    let reset = "\x1b[0m";
    let mut errors = 0;

    // Display config
    println!("Region:             {}", config.region_name());
    println!("Output directory:   {}", config.output_dir().display());
    println!("Download metadata:  {}", config.download_metadata());
    println!("Log directory:      {}", config.log_dir(data_dir).display());
    println!("Keep logs (days):   {}", config.keep_logs_days());
    let ignored = config.ignored_books();
    if !ignored.is_empty() {
        println!("Ignored books:      {}", ignored.join(", "));
    }
    println!();

    // Validate region
    match config::get_region(config.region_name()) {
        Ok(_) => println!(
            "{green}OK{reset}  Region '{}' is valid.",
            config.region_name()
        ),
        Err(e) => {
            println!("{red}ERR{reset} {e}");
            errors += 1;
        }
    }

    // Build Tera and validate templates
    let render_options = renderer::RenderOptions::from_config(config);

    let tera = match renderer::build_tera(&render_options) {
        Ok(t) => {
            println!("{green}OK{reset}  Templates parse successfully.");
            Some(t)
        }
        Err(e) => {
            println!("{red}ERR{reset} Template syntax error: {e:#}");
            errors += 1;
            None
        }
    };

    // Test-render with dummy data
    if let Some(tera) = tera {
        let dummy_book = models::Book {
            id: "00000".to_string(),
            title: "Test Book: A Subtitle".to_string(),
            author: "Test Author".to_string(),
            asin: Some("B00TEST".to_string()),
            url: Some("https://www.amazon.com/dp/B00TEST".to_string()),
            image_url: Some("https://example.com/cover.jpg".to_string()),
            last_annotated_date: Some(jiff::civil::date(2024, 1, 1)),
        };
        let dummy_highlights = vec![models::Highlight {
            id: "00001".to_string(),
            text: Some("Test highlight text.".to_string()),
            location: Some("100".to_string()),
            page: Some("1".to_string()),
            note: Some("Test note.".to_string()),
            color: Some("yellow".to_string()),
        }];
        let dummy_metadata = models::BookMetadata {
            isbn: Some("1234567890".to_string()),
            pages: Some("200".to_string()),
            publication_date: Some("January 1, 2024".to_string()),
            publisher: Some("Test Publisher".to_string()),
            author_url: Some("https://example.com/author".to_string()),
        };
        let dummy_entry = BookHighlights {
            book: dummy_book,
            highlights: dummy_highlights,
            metadata: Some(dummy_metadata),
        };

        match renderer::render_file(
            &tera,
            "book.tera",
            "highlight.tera",
            &dummy_entry,
            render_options.colours,
        ) {
            Ok(_) => println!("{green}OK{reset}  Test render succeeded."),
            Err(e) => {
                println!("{red}ERR{reset} Test render failed: {e:#}");
                errors += 1;
            }
        }
    }

    // Validate email config
    if let Some(email) = &config.email {
        let mut email_ok = true;
        if email.to.is_empty() {
            println!("{red}ERR{reset} Email 'to' address is empty.");
            errors += 1;
            email_ok = false;
        }
        if email.from.is_empty() {
            println!("{red}ERR{reset} Email 'from' address is empty.");
            errors += 1;
            email_ok = false;
        }
        if email.resend_api_key.is_empty() {
            println!("{red}ERR{reset} Email 'resend_api_key' is empty.");
            errors += 1;
            email_ok = false;
        }
        if email_ok {
            println!("{green}OK{reset}  Email config valid (to: {}).", email.to);
        }
    }

    // Validate filename template
    if let Some(tmpl) = render_options.filename_template {
        let dummy_book = models::Book {
            id: "00000".to_string(),
            title: "Test Book".to_string(),
            author: "Test Author".to_string(),
            asin: None,
            url: None,
            image_url: None,
            last_annotated_date: Some(jiff::civil::date(2024, 1, 1)),
        };
        let result = scraper::book_filename(&dummy_book, None, Some(tmpl));
        println!("{green}OK{reset}  Filename template produces: {result}");
    } else {
        println!("{green}OK{reset}  Using default filename template.");
    }

    println!();
    if errors > 0 {
        println!("{red}{errors} error(s) found.{reset}");
        std::process::exit(1);
    } else {
        println!("{green}All checks passed.{reset}");
    }

    Ok(())
}

fn cmd_list(
    config: &config::Config,
    data_dir: &std::path::Path,
    region_override: Option<&str>,
    use_archive: Option<&std::path::Path>,
) -> Result<()> {
    let region_name = region_override.unwrap_or(config.region_name());
    let region = config::get_region(region_name)?;

    let use_arc = use_archive.map(Archive::new);

    let html = scraper::fetch_notebook_html(region, use_arc.as_ref(), None, data_dir)?;
    let books = scraper::scrape_books(&html, region)?;

    if books.is_empty() {
        info!("No books found in your Kindle library.");
        return Ok(());
    }

    println!(
        "{:<15} {:<50} {:<30} LAST ANNOTATED",
        "ASIN", "TITLE", "AUTHOR"
    );
    println!("{}", "-".repeat(110));

    for book in &books {
        let asin = book.asin.as_deref().unwrap_or("-");
        let title = if book.title.len() > 48 {
            format!("{}…", &book.title[..47])
        } else {
            book.title.clone()
        };
        let author = if book.author.len() > 28 {
            format!("{}…", &book.author[..27])
        } else {
            book.author.clone()
        };
        let date = book
            .last_annotated_date
            .map(|d| d.strftime("%Y-%m-%d").to_string())
            .unwrap_or_else(|| "-".to_string());

        println!("{:<15} {:<50} {:<30} {}", asin, title, author, date);
    }

    info!("{} books found.", books.len());
    Ok(())
}

fn cmd_sync(
    config: &config::Config,
    data_dir: &std::path::Path,
    cmd: Commands,
    logging: &Logging,
) -> Result<()> {
    let Commands::Sync {
        output_dir: output_dir_override,
        region,
        all: sync_all,
        book,
        save_archive,
        use_archive,
        email: send_email,
    } = cmd
    else {
        unreachable!()
    };

    // Validate --email flag early
    let email_config = if send_email {
        let ec = config
            .email
            .as_ref()
            .context("--email flag requires [email] section in config.toml")?;
        Some(ec)
    } else {
        None
    };

    // Set up per-run log file
    let log_dir = config.log_dir(data_dir);
    let log_file = match log_config::init_run_log(
        &logging.handle,
        logging.verbose,
        &log_dir,
        logging.rolling_dir.as_deref(),
    ) {
        Ok(path) => {
            debug!("Run log: {}", path.display());
            Some(path)
        }
        Err(e) => {
            warn!("Could not create run log: {e}");
            None
        }
    };

    let region_name = region.as_deref().unwrap_or(config.region_name());
    let region = config::get_region(region_name)?;
    let output_dir = output_dir_override.unwrap_or_else(|| config.output_dir());
    let download_metadata = config.download_metadata();
    let render_options = renderer::RenderOptions::from_config(config);

    let use_arc = use_archive.as_deref().map(Archive::new);
    let save_arc = save_archive.as_deref().map(Archive::new);

    let run = SyncRun {
        region,
        output_dir: &output_dir,
        download_metadata,
        render_options: &render_options,
        use_arc: use_arc.as_ref(),
        save_arc: save_arc.as_ref(),
        sync_all,
        specific_asin: book.as_deref(),
    };

    let sync_start_time = jiff::ZonedDateTime::now().datetime();
    let sync_start = std::time::Instant::now();

    // Run the sync, capturing results or error for the email report
    let sync_result = run_sync(config, data_dir, &run);

    let total_elapsed = sync_start.elapsed();

    // Build report and send email if requested
    if let Some(ec) = email_config {
        let report = build_report(
            &sync_result,
            total_elapsed,
            sync_start_time,
            log_file.clone(),
            run.mode(),
        );

        if let Err(e) = email::send_sync_email(ec, &report) {
            warn!("Failed to send email report: {e}");
        }
    }

    // Clean up old log files
    log_config::cleanup_old_logs(&log_dir, config.keep_logs_days());

    // Return the original sync result (discard the extra data)
    sync_result.map(|_| ())
}

/// Counts and per-book results from a sync: (synced, skipped, highlights, books).
type SyncOutcome = (usize, usize, usize, Vec<email::BookSyncResult>);

/// What one sync reads, writes and renders.
struct SyncRun<'a> {
    region: &'static config::AmazonRegion,
    output_dir: &'a std::path::Path,
    download_metadata: bool,
    render_options: &'a renderer::RenderOptions<'a>,
    use_arc: Option<&'a Archive>,
    save_arc: Option<&'a Archive>,
    sync_all: bool,
    specific_asin: Option<&'a str>,
}

impl SyncRun<'_> {
    /// How the email report describes this run.
    fn mode(&self) -> email::SyncMode {
        email::SyncMode {
            source: if self.use_arc.is_some() {
                email::SyncSource::Archive
            } else {
                email::SyncSource::Amazon
            },
            save_archive: self.save_arc.is_some(),
            sync_all: self.sync_all,
            single_book: self.specific_asin.is_some(),
        }
    }
}

/// The sync report email's content, from a sync's outcome or its error.
fn build_report(
    sync_result: &Result<SyncOutcome>,
    duration: std::time::Duration,
    start_time: jiff::civil::DateTime,
    log_file: Option<PathBuf>,
    mode: email::SyncMode,
) -> email::SyncReport {
    match sync_result {
        Ok((synced_count, skipped_count, total_highlights, book_results)) => email::SyncReport {
            synced_count: *synced_count,
            skipped_count: *skipped_count,
            total_highlights: *total_highlights,
            duration,
            start_time,
            books: book_results.clone(),
            error: None,
            log_file,
            mode,
            session_expired: false,
        },
        Err(e) => {
            let err_msg = format!("{e:#}");
            let session_expired =
                err_msg.contains("session has expired") || err_msg.contains("No saved session");
            email::SyncReport {
                synced_count: 0,
                skipped_count: 0,
                total_highlights: 0,
                duration,
                start_time,
                books: vec![],
                error: Some(err_msg),
                log_file,
                mode,
                session_expired,
            }
        }
    }
}

/// Inner sync logic, returns stats for the email report.
fn run_sync(
    config: &config::Config,
    data_dir: &std::path::Path,
    run: &SyncRun,
) -> Result<SyncOutcome> {
    let &SyncRun {
        region,
        output_dir,
        download_metadata,
        render_options,
        use_arc,
        save_arc,
        sync_all,
        specific_asin,
    } = run;

    // Validate session early to avoid Chrome login fallback in unattended syncs
    if use_arc.is_none() {
        auth::check_session(region, data_dir)?;
    }

    // Fetch book list (uses headless Chrome for JS-rendered content)
    let html = scraper::fetch_notebook_html(region, use_arc, save_arc, data_dir)?;
    let all_books = scraper::scrape_books(&html, region)?;

    // Determine which books to sync
    let existing = sync::scan_existing_files(output_dir)?;
    let state = config::SyncState::load(data_dir);

    let books_to_process = if let Some(asin) = specific_asin {
        all_books
            .into_iter()
            .filter(|b| b.asin.as_deref() == Some(asin))
            .collect::<Vec<_>>()
    } else if sync_all {
        all_books
    } else {
        sync::books_to_sync(&all_books, &existing, state.last_sync_date())
    };

    // Filter out ignored books (case-insensitive substring match)
    let ignored = config.ignored_books();
    let books_to_process: Vec<_> = if ignored.is_empty() {
        books_to_process
    } else {
        let before = books_to_process.len();
        let filtered: Vec<_> = books_to_process
            .into_iter()
            .filter(|b| {
                let title_lower = b.title.to_lowercase();
                !ignored
                    .iter()
                    .any(|ig| title_lower.contains(&ig.to_lowercase()))
            })
            .collect();
        let skipped = before - filtered.len();
        if skipped > 0 {
            info!("Skipped {} ignored book(s).", skipped);
        }
        filtered
    };

    if books_to_process.is_empty() {
        info!("All books are up to date.");
        return Ok((0, 0, 0, vec![]));
    }

    // HTTP client for highlight/metadata fetches; an archive run has none,
    // so nothing in it can reach the network.
    let client = match use_arc {
        Some(_) => None,
        None => Some(auth::authenticate(region, data_dir)?),
    };

    let total = books_to_process.len();
    info!(
        "Syncing {} book(s) at {}...",
        total,
        jiff::ZonedDateTime::now().strftime("%H:%M:%S")
    );
    let sync_start = std::time::Instant::now();

    let mut synced_count: usize = 0;
    let mut skipped_count: usize = 0;
    let mut total_highlights: usize = 0;
    let mut book_results: Vec<email::BookSyncResult> = Vec::new();

    for (i, book) in books_to_process.iter().enumerate() {
        let book_start = std::time::Instant::now();
        info!(
            "  [{}/{}] {} by {}...",
            i + 1,
            total,
            scraper::shorten_title(&book.title),
            book.author
        );

        let highlights =
            scraper::scrape_book_highlights(client.as_ref(), region, book, use_arc, save_arc)
                .with_context(|| format!("Failed to scrape highlights for {}", book.title))?;

        if highlights.is_empty() {
            info!("    no highlights, skipping.");
            skipped_count += 1;
            book_results.push(email::BookSyncResult {
                title: scraper::shorten_title(&book.title),
                author: book.author.clone(),
                highlight_count: 0,
                duration: book_start.elapsed(),
                status: email::BookSyncStatus::Skipped,
            });
            continue;
        }

        let metadata = if download_metadata {
            scraper::scrape_book_metadata(client.as_ref(), book, use_arc, save_arc).ok()
        } else {
            None
        };

        let entry = BookHighlights {
            book: book.clone(),
            highlights,
            metadata,
        };

        let existing_file = existing.find(book);

        let path = sync::sync_book(&entry, output_dir, existing_file, render_options)?;

        let hl_count = entry.highlights.len();
        let book_elapsed = book_start.elapsed();
        info!(
            "    {} highlights -> {} ({:.1}s)",
            hl_count,
            path.display(),
            book_elapsed.as_secs_f64()
        );
        synced_count += 1;
        total_highlights += hl_count;
        book_results.push(email::BookSyncResult {
            title: scraper::shorten_title(&book.title),
            author: book.author.clone(),
            highlight_count: hl_count,
            duration: book_elapsed,
            status: email::BookSyncStatus::Synced,
        });
    }

    // Record successful sync (skip for archive-only runs)
    if use_arc.is_none() {
        let mut state = config::SyncState::load(data_dir);
        state.record_sync();
        if let Err(e) = state.save(data_dir) {
            warn!("Could not save sync state: {e}");
        }
    }

    let total_elapsed = sync_start.elapsed();
    info!(
        "Done at {}! Synced {} books ({} highlights) in {:.1}s. {} skipped (no highlights).",
        jiff::ZonedDateTime::now().strftime("%H:%M:%S"),
        synced_count,
        total_highlights,
        total_elapsed.as_secs_f64(),
        skipped_count
    );

    Ok((synced_count, skipped_count, total_highlights, book_results))
}

fn cmd_resync(
    config: &config::Config,
    data_dir: &std::path::Path,
    file_path: &std::path::Path,
    region_override: Option<&str>,
    save_archive: Option<&std::path::Path>,
    use_archive: Option<&std::path::Path>,
) -> Result<()> {
    let region_name = region_override.unwrap_or(config.region_name());
    let region = config::get_region(region_name)?;
    // An existing file only takes new highlights and frontmatter, so the
    // file and filename templates never apply.
    let render_options = renderer::RenderOptions {
        file_template: None,
        filename_template: None,
        ..renderer::RenderOptions::from_config(config)
    };

    let use_arc = use_archive.map(Archive::new);
    let save_arc = save_archive.map(Archive::new);

    // Read the file and extract frontmatter
    let existing = sync::load_existing_file(file_path)?;

    let asin = existing
        .frontmatter
        .asin
        .as_deref()
        .context("File has no ASIN in frontmatter — cannot resync without it")?;

    info!(
        "Resyncing \"{}\" (ASIN: {})...",
        existing.frontmatter.title, asin
    );

    let client = match use_arc {
        Some(_) => None,
        None => Some(auth::authenticate(region, data_dir)?),
    };

    let book = models::Book {
        id: existing.frontmatter.book_id.clone(),
        title: existing.frontmatter.title.clone(),
        author: existing.frontmatter.author.clone(),
        asin: Some(asin.to_string()),
        url: Some(format!("https://www.amazon.com/dp/{asin}")),
        image_url: existing.frontmatter.book_image_url.clone(),
        last_annotated_date: existing
            .frontmatter
            .last_annotated_date
            .as_deref()
            .and_then(|s| jiff::civil::Date::strptime("%Y-%m-%d", s).ok()),
    };

    let highlights = scraper::scrape_book_highlights(
        client.as_ref(),
        region,
        &book,
        use_arc.as_ref(),
        save_arc.as_ref(),
    )
    .context("Failed to scrape highlights")?;

    if highlights.is_empty() {
        info!("No highlights found.");
        return Ok(());
    }

    let metadata = if config.download_metadata() {
        scraper::scrape_book_metadata(client.as_ref(), &book, use_arc.as_ref(), save_arc.as_ref())
            .ok()
    } else {
        None
    };

    let entry = BookHighlights {
        book,
        highlights,
        metadata,
    };

    let output_dir = existing.path.parent().unwrap();
    let path = sync::sync_book(&entry, output_dir, Some(&existing), &render_options)?;

    info!(
        "{} highlights -> {}",
        entry.highlights.len(),
        path.display()
    );
    Ok(())
}
