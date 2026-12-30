mod auth;
mod gtfs_csv;
mod importer;

use auth::{FeedAuthConfig, FeedEndpoint, SecretResolver};
use anyhow::Result;
use importer::{FeedConfig, StaticImporter};
use std::time::Duration;
use tokio_postgres::NoTls;
use tokio_postgres::types::Json;
use tracing::{error, info};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "gtfs_static_importer=info".into()),
        )
        .init();

    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/gtfs".into());

    let (mut pg, connection) = tokio_postgres::connect(&db_url, NoTls).await?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            error!("PostgreSQL connection error: {e}");
        }
    });

    // Optional: raise maintenance_work_mem for this session to speed up index creation
    pg.execute("SET maintenance_work_mem = '512MB'", &[]).await?;

    let secrets = SecretResolver::from_env();
    let importer = StaticImporter::new(secrets)?;

    // Daily polling loop (or pass `--once` if triggered externally)
    let run_once = std::env::args().any(|a| a == "--once");

    loop {
        let feeds = load_active_feeds(&pg).await?;
        info!(count = feeds.len(), "Starting static GTFS sync cycle");

        for feed in feeds {
            if let Err(err) = importer.sync_feed(&mut pg, &feed).await {
                // Isolate failures per city so one broken feed never blocks other cities
                error!(feed = %feed.slug, "Static sync failed: {err:#}");
            }
        }

        if run_once {
            break;
        }
        tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
    }

    Ok(())
}

async fn load_active_feeds(pg: &tokio_postgres::Client) -> Result<Vec<FeedConfig>> {
    let rows = pg
        .query(
            "SELECT feed_id, slug, static_url, static_etag, auth_headers
             FROM meta.feeds
             WHERE is_active = TRUE
             ORDER BY feed_id",
            &[],
        )
        .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let Json(auth_cfg): Json<FeedAuthConfig> = r.get(4);
            FeedConfig {
                feed_id: r.get(0),
                slug: r.get(1),
                static_url: r.get(2),
                static_etag: r.get(3),
                auth_headers: auth_cfg.for_endpoint(FeedEndpoint::Static).clone(),
            }
        })
        .collect())
}