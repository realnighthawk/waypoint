//! Pilot's database outlives it.

mod support;

use pilot::store;
use support::Pilot;

#[tokio::test]
async fn a_database_is_made_kept_and_reopened() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("made/for/it/pilot.db");
    let db = store::open(&path).await.unwrap();
    sqlx::query("INSERT INTO connections (name, url, auth, secrets) VALUES ('kept', 'https://x', '{}', '')").execute(&db).await.unwrap();
    sqlx::query("INSERT INTO tools (connection, name, definition, definition_hash) VALUES ('kept', 't', '{}', '')")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;

    let db = store::open(&path).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, String>("SELECT name FROM connections").fetch_one(&db).await.unwrap(), "kept");
    sqlx::query("DELETE FROM connections").execute(&db).await.unwrap();
    let tools: i64 = sqlx::query_scalar("SELECT count(*) FROM tools").fetch_one(&db).await.unwrap();
    assert_eq!(tools, 0, "a connection's tools go with it");
}

#[tokio::test]
async fn old_calls_are_forgotten() {
    let pilot = Pilot::start().await;
    for age in ["-40 days", "-1 days"] {
        sqlx::query(
            "INSERT INTO tool_calls (connection, tool, ok, called_at) VALUES ('c', 't', 1, strftime('%Y-%m-%dT%H:%M:%fZ', 'now', $1))",
        )
        .bind(age)
        .execute(&pilot.state.db)
        .await
        .unwrap();
    }
    assert_eq!(pilot::calls::prune(&pilot.state.db, 30).await.unwrap(), 1);
}
