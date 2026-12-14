mod announce;
mod categories;
mod config;
mod db;
mod doc;
mod error;
mod ids;
mod local_accounts;
mod media;
mod msc;
#[cfg(feature = "orcid-linking")]
mod orcid;
mod papers;
mod seed;
mod timestamp;
mod util;
mod web;

use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

use crate::config::Config;
use crate::db::now;
use crate::web::AppState;


#[derive(Parser)]
#[command(name = "prepaper", version, about = "Registry for announcing research results before the paper is written")]
struct Cli {
    /// Configuration file (TOML). Without one, development defaults are used.
    #[arg(long, short)]
    config: Option<PathBuf>,
    /// Override the database path.
    #[arg(long)]
    db: Option<PathBuf>,
    /// Override the listen address.
    #[arg(long)]
    bind: Option<String>,
    /// Override the public URL (base_url), used in redirects and links: e.g.
    /// http://192.168.1.20:3000 with --bind 0.0.0.0:3000 to try the dev server
    /// from a phone.
    #[arg(long)]
    base_url: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the web server (default).
    Serve,
    /// Announce all pending submissions now.
    Announce,
    /// Print the data export for an account.
    Export { account: String },
    /// Show the optional, unverified contact address for one account.
    Contact { username: String },
    /// Grant or revoke administrator rights for an existing account.
    Admin {
        account: String,
        #[arg(long)]
        revoke: bool,
    },
    /// Create a single-use invitation to submit announcements, valid for one week.
    Invite,
    /// Grant or revoke permission to issue pilot invitations.
    Inviter {
        username: String,
        #[arg(long)]
        revoke: bool,
    },
    /// Restore or revoke an account's access to optional ORCID linking.
    OrcidAccess { username: String, #[arg(long)] revoke: bool },
    /// Issue a one-hour recovery code after verifying the account holder.
    Recover { username: String },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,tower_http=warn")))
        .with_target(false)
        .init();

    let cli = Cli::parse();
    let cfg = Config::load(cli.config.as_deref(), cli.bind, cli.base_url, cli.db)?;
    let pool = db::open(&cfg.database)?;

    match cli.command.unwrap_or(Command::Serve) {
        Command::Announce => {
            let mut c = pool.get()?;
            let s = announce::run(&mut c, now(), now(), cfg.announce.review)?;
            println!("announced {} new, {} revised", s.new, s.revised);
            Ok(())
        }
        Command::Export { account } => {
            let c = pool.get()?;
            let uid = account_id(&c, &account)?;
            println!("{}", serde_json::to_string_pretty(&web::account::export_json(&c, uid)?)?);
            Ok(())
        }
        Command::Contact { username } => {
            let c = pool.get()?;
            let uid = account_id(&c, &username)?;
            match local_accounts::contact_email(&c, uid)? {
                Some(email) => println!("Unverified contact email for {username}: {email}"),
                None => println!("No contact email saved for {username}."),
            }
            Ok(())
        }
        Command::Admin { account, revoke } => {
            let mut c = pool.get()?;
            let tx = db::write_tx(&mut c)?;
            let uid = account_id(&tx, &account)?;
            tx.execute("UPDATE users SET is_admin = ?2 WHERE id = ?1", rusqlite::params![uid, !revoke])?;
            tx.commit()?;
            println!("Administrator permission {}", if revoke { "revoked" } else { "granted" });
            Ok(())
        }
        Command::Invite => {
            let c = pool.get()?;
            let secret = local_accounts::issue_invite(&c, None, now())?;
            println!("{}/invite#{}", cfg.base_url, secret);
            Ok(())
        }
        Command::Inviter { username, revoke } => {
            let mut c = pool.get()?;
            let name = local_accounts::username(&username).ok_or_else(|| anyhow::anyhow!("invalid username"))?;
            local_accounts::set_inviter(&mut c, &name, !revoke)?;
            println!("Invitation permission {}", if revoke { "revoked" } else { "granted" });
            Ok(())
        }
        Command::OrcidAccess { username, revoke } => {
            let mut c = pool.get()?;
            let name = local_accounts::username(&username).ok_or_else(|| anyhow::anyhow!("invalid username"))?;
            local_accounts::set_orcid_access(&mut c, &name, !revoke)?;
            println!("ORCID linking permission {}", if revoke { "revoked" } else { "granted" });
            Ok(())
        }
        Command::Recover { username } => {
            let mut c = pool.get()?;
            let username = local_accounts::username(&username).ok_or_else(|| anyhow::anyhow!("invalid username"))?;
            let code = local_accounts::issue_temporary_recovery(&mut c, &username)?;
            println!("{code}");
            eprintln!("Share privately with the verified account holder. Expires in one hour. Reset page: {}/reset-password", cfg.base_url);
            Ok(())
        }
        Command::Serve => serve(cfg, pool).await,
    }
}

fn account_id(c: &rusqlite::Connection, account: &str) -> anyhow::Result<i64> {
    use rusqlite::OptionalExtension;
    let name = local_accounts::username(account).ok_or_else(|| anyhow::anyhow!("invalid username"))?;
    let uid = c.query_row("SELECT user_id FROM local_accounts WHERE username = ?1", [name], |r| r.get(0)).optional()?;
    uid.ok_or_else(|| anyhow::anyhow!("account not found"))
}

async fn serve(cfg: Config, pool: db::Pool) -> anyhow::Result<()> {
    timestamp::check_mode(&*pool.get()?, &cfg)?;
    if !cfg.is_dev() {
        let c = pool.get()?;
        anyhow::ensure!(db::meta_get(&c, "mock_orcid")?.is_none(), "a database used for mock ORCID verification requires dev mode");
        anyhow::ensure!(db::meta_get(&c, "demo_data")?.is_none(), "development demo accounts require dev mode");
    }
    if cfg.is_dev() {
        tracing::warn!("DEVELOPMENT MODE: do not expose this server");
        if cfg.seed_demo_data {
            let mut c = pool.get()?;
            if seed::seed_if_empty(&mut c, &cfg)? {
                tracing::info!("seeded demo data");
            }
            seed::timestamp_example(&mut c)?;
        }
    }
    let bind = cfg.bind.clone();
    let base = cfg.base_url.clone();
    let state = AppState::new(cfg, pool)?;
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    timestamp::start(&state);

    tokio::spawn(announce::scheduler(state.clone()));
    tokio::spawn(maintenance(state.clone()));

    let app = web::router(state);
    tracing::info!("listening on {bind}, public URL {base}");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

/// Periodic clean-up implementing the retention periods.
async fn maintenance(state: AppState) {
    loop {
        let r = state.cfg.retention.clone();
        let res = db::run(&state.db, move |c| {
            let t = now();
            let sessions = c.execute("DELETE FROM sessions WHERE expires_at < ?1", [t])?;
            c.execute("DELETE FROM orcid_requests WHERE expires_at <= ?1", [t])?;
            let activity = c.execute("DELETE FROM activity WHERE created_at < ?1", [t - r.activity_days * 86400])?;
            c.execute("DELETE FROM invites WHERE expires_at <= ?1", [t])?;
            c.execute("DELETE FROM paper_claims WHERE expires_at <= ?1", [t])?;
            let blobs = db::gc_blobs(c)?;
            Ok((sessions, activity, blobs))
        })
        .await;
        match res {
            Ok((s, a, b)) if s + a + b > 0 => {
                tracing::info!(sessions = s, activity = a, blobs = b, "retention clean-up")
            }
            Ok(_) => {}
            Err(e) => tracing::error!("maintenance failed: {e}"),
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}
