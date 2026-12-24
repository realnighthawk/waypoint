//! Tower's own key (`common::tls`), kept in its database so that a restarted or moved Tower is still the one its devices know.

use common::tls::TowerKey;
use sqlx::PgPool;

/// The key, made the first time.
pub async fn load(db: &PgPool) -> anyhow::Result<TowerKey> {
    let stored = async || {
        sqlx::query_as::<_, (Vec<u8>, Vec<u8>)>("SELECT certificate, key FROM link_key")
            .fetch_optional(db)
            .await
            .map(|row| row.map(|(certificate, key)| TowerKey { certificate, key }))
    };
    if let Some(key) = stored().await? {
        return Ok(key);
    }
    let made = TowerKey::generate()?;
    // Another Tower starting on this database may have been first: its key is the one.
    sqlx::query("INSERT INTO link_key (certificate, key) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(&made.certificate)
        .bind(&made.key)
        .execute(db)
        .await?;
    stored().await?.ok_or_else(|| anyhow::anyhow!("Tower's key was not kept"))
}
