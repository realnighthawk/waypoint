//! The icons clients draw for connections: listed from Pilot's database, the image kept in the object store under the icon's name.
//! An icon is added by uploading it, which is also how a person brings their own.

use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use common::contract::check_connection_name;
use object_store::{ObjectStoreExt, PutPayload, path::Path as Key};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{ApiError, ApiResult, AppState};

/// The largest icon accepted.
pub const MAX_BYTES: usize = 256 * 1024;
const TYPES: [&str; 4] = ["image/svg+xml", "image/png", "image/webp", "image/jpeg"];

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
struct Listed {
    name: String,
    content_type: String,
    mono: bool,
}

/// `GET /api/icons`: every icon, for a picker.
pub async fn list(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let items: Vec<Listed> = sqlx::query_as("SELECT name, content_type, mono FROM icons ORDER BY name").fetch_all(&state.db).await?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
pub struct Fetch {
    /// Pixels: an SVG icon is drawn as a square PNG this size. Any other image is returned as it is.
    size: Option<u32>,
}

/// `GET /api/icons/<name>[?size=<px>]`: the image.
pub async fn get(State(state): State<AppState>, Path(name): Path<String>, Query(fetch): Query<Fetch>) -> ApiResult<Response> {
    let content_type: Option<String> =
        sqlx::query_scalar("SELECT content_type FROM icons WHERE name = $1").bind(&name).fetch_optional(&state.db).await?;
    let Some(content_type) = content_type else { return Err(ApiError::NotFound(format!("no icon {name:?}"))) };
    let image = state.icons.get(&Key::from(name.as_str())).await.map_err(|e| ApiError::Internal(e.into()))?;
    let bytes = image.bytes().await.map_err(|e| ApiError::Internal(e.into()))?;
    let (content_type, bytes) = match fetch.size {
        Some(size) if content_type == "image/svg+xml" => ("image/png".to_owned(), Bytes::from(png(&bytes, size.clamp(16, 512))?)),
        _ => (content_type, bytes),
    };
    Ok(([(header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, "private, max-age=300".to_owned())], bytes).into_response())
}

/// An SVG drawn into a transparent square PNG, scaled to fit and centred.
fn png(svg: &[u8], size: u32) -> ApiResult<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree =
        usvg::Tree::from_data(svg, &usvg::Options::default()).map_err(|e| ApiError::Internal(anyhow::anyhow!("a stored SVG: {e}")))?;
    let (width, height, side) = (tree.size().width(), tree.size().height(), size as f32);
    let scale = side / width.max(height);
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("a square of 16 to 512 pixels");
    let fit = tiny_skia::Transform::from_scale(scale, scale).post_translate((side - width * scale) / 2.0, (side - height * scale) / 2.0);
    resvg::render(&tree, fit, &mut pixmap.as_mut());
    pixmap.encode_png().map_err(|e| ApiError::Internal(e.into()))
}

#[derive(Debug, Deserialize)]
pub struct Upload {
    #[serde(default)]
    mono: bool,
}

/// `PUT /api/icons/<name>[?mono=true]`: the image as the body, its type as `Content-Type`. Replaces an icon of that name.
pub async fn put(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(upload): Query<Upload>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<StatusCode> {
    check_connection_name(&name).map_err(|_| ApiError::BadRequest(format!("{name:?} is not an icon name")))?;
    let content_type = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    if !TYPES.contains(&content_type) {
        return Err(ApiError::BadRequest(format!("an icon is one of {}", TYPES.join(", "))));
    }
    if body.is_empty() || body.len() > MAX_BYTES {
        return Err(ApiError::BadRequest(format!("an icon is 1 byte to {} KiB", MAX_BYTES / 1024)));
    }
    state.icons.put(&Key::from(name.as_str()), PutPayload::from(body)).await.map_err(|e| ApiError::Internal(e.into()))?;
    sqlx::query(
        "INSERT INTO icons (name, content_type, mono) VALUES ($1, $2, $3)
         ON CONFLICT (name) DO UPDATE SET content_type = $2, mono = $3, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
    )
    .bind(&name)
    .bind(content_type)
    .bind(upload.mono)
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
