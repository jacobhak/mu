use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use mu_push::store::{now, uuid_v4};
use mu_push::web_push::Vapid;
use mu_push::{ApnsDelivery, Broker, Config, MultiDelivery, Publisher, Store, WebPushDelivery, http};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser)]
#[command(name = "mu-push", about = "Self-hosted push broker (Web Push PWA and APNs sandbox)")]
struct Cli {
    #[arg(long)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the loopback HTTP broker.
    Serve,
    /// List registrations (tokens and endpoints are never printed).
    List,
    /// Revoke a registration; its ID can never be enrolled again.
    Revoke { registration: String },
    /// Generate a fresh P-256 VAPID keypair (private key on stdout, public key on stderr).
    GenerateVapidKey,
}

#[tokio::main]
async fn main() -> Result<()> {
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|_| anyhow::anyhow!("a rustls crypto provider is already installed"))?;
    let cli = Cli::parse();
    if matches!(cli.cmd, Cmd::GenerateVapidKey) {
        let (priv_b64, pub_b64) = Vapid::generate()?;
        println!("{priv_b64}");
        eprintln!("public key: {pub_b64}");
        return Ok(());
    }
    let config_path = cli.config.context("--config is required")?;
    let cfg = Config::load_unchecked(&config_path)?;
    match cli.cmd {
        Cmd::Serve => serve(cfg).await,
        Cmd::List => {
            let store = Store::open(&cfg.database)?;
            for r in store.list().map_err(|e| anyhow::anyhow!("{e}"))? {
                let state = if r.has_token { "active" } else { "no-target" };
                println!("{}\t{}\t{state}\tcreated={}\tupdated={}", r.id, r.kind, r.created, r.updated);
            }
            Ok(())
        }
        Cmd::Revoke { registration } => {
            let Some(id) = uuid_v4(&registration) else {
                bail!("not a UUIDv4: {registration}");
            };
            Store::open(&cfg.database)?.revoke(&id, now()).map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("revoked {id}");
            Ok(())
        }
        Cmd::GenerateVapidKey => unreachable!(),
    }
}

async fn serve(cfg: Config) -> Result<()> {
    let secrets = cfg.read_secrets()?;
    let apns = match &cfg.apns {
        Some(a) => Some(ApnsDelivery::new(&a.topic, &a.team_id, &a.key_id, &a.key_file).context("configure APNs")?),
        None => None,
    };
    let web = match &cfg.web_push {
        Some(w) => Some(WebPushDelivery::new(&w.subject, &w.vapid_key_file).context("configure Web Push")?),
        None => None,
    };
    let web_meta =
        web.as_ref().map(|w| (w.public_key().to_owned(), cfg.web_push.as_ref().and_then(|c| c.public_url.clone())));
    let publishers =
        secrets.publishers.iter().map(|(name, source, secret)| Publisher::new(name, source, secret)).collect();
    let store = Store::open(&cfg.database)?;
    let apns_enabled = apns.is_some();
    let mut broker =
        Broker::new(store, publishers, &secrets.enroll, MultiDelivery { apns, web }).with_apns_enabled(apns_enabled);
    if let Some((pub_key, pub_url)) = web_meta {
        broker = broker.with_web_push(pub_key, pub_url);
    }
    let broker = Arc::new(broker);
    let listener = tokio::net::TcpListener::bind(cfg.listen).await.with_context(|| format!("bind {}", cfg.listen))?;
    eprintln!("mu-push: listening on {}", cfg.listen);
    tokio::select! {
        r = http::serve(listener, broker) => r.context("serve"),
        _ = tokio::signal::ctrl_c() => Ok(()),
    }
}
