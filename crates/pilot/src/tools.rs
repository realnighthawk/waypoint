//! The tools each connection offers (scope rows 2 and 4): stored as the service last described them, listed at the detail a client asks
//! for, and switched off or on by the person.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
};
use common::contract::{AGENT_HEADER, CALLER_HEADER, OfferedTools, TOOL_SEPARATOR, ToolCall, ToolName, ToolNameError};
use common::link::Offers;
use rmcp::model::{CallToolResult, JsonObject, Tool};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlJson;

use crate::calls::Outcome;
use crate::policy;
use crate::{
    api::{ApiError, ApiResult, AppState},
    connections::Status,
    store::Db,
};

/// A hash of a tool's whole definition, so a changed tool can be noticed (and later held for approval).
fn definition_hash(definition: &Value) -> String {
    Sha256::digest(definition.to_string()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Stores what a connection's service offers now, and marks the connection available. A switch survives a re-read. True if what
/// agents see changed: a tool came, went or is defined anew, or the connection was not available. A re-read that finds the same
/// tools is not a change, so agents are not told to list their tools again for it.
pub async fn replace(db: &Db, connection: &str, tools: Vec<Tool>) -> anyhow::Result<bool> {
    let mut tx = crate::store::writing(db).await?;
    let was: std::collections::HashMap<String, String> = sqlx::query_as("SELECT name, definition_hash FROM tools WHERE connection = $1")
        .bind(connection)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM connections WHERE name = $1").bind(connection).fetch_optional(&mut *tx).await?;
    let mut changed = status.as_deref() != Some(Status::Available.as_str()) || was.len() != tools.len();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    sqlx::query("DELETE FROM tools WHERE connection = $1 AND name NOT IN (SELECT value FROM json_each($2))")
        .bind(connection)
        .bind(SqlJson(&names))
        .execute(&mut *tx)
        .await?;
    for tool in &tools {
        let definition = serde_json::to_value(tool)?;
        let hash = definition_hash(&definition);
        changed |= was.get(tool.name.as_ref()) != Some(&hash);
        sqlx::query(
            "INSERT INTO tools (connection, name, definition, definition_hash) VALUES ($1, $2, $3, $4)
             ON CONFLICT (connection, name) DO UPDATE SET definition = $3, definition_hash = $4",
        )
        .bind(connection)
        .bind(tool.name.as_ref())
        .bind(&definition)
        .bind(hash)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("UPDATE connections SET status = $2, last_error = NULL, synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE name = $1")
        .bind(connection)
        .bind(Status::Available.as_str())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(changed)
}

/// Every tool agents may use now: switched on, of a connection whose service is reachable. Named as the service names them.
pub async fn offered(db: &Db) -> sqlx::Result<Vec<(String, Tool)>> {
    offered_of(db, &[Status::Available]).await
}

/// The same for while this device sleeps: one still opening counts with the tools it last read, as it will offer them once open.
/// Said while just woken, for a moment, it would otherwise leave Tower listing this device without them until it next linked.
/// One that is unavailable or failed is left out, as now.
async fn offered_while_asleep(db: &Db) -> sqlx::Result<Vec<(String, Tool)>> {
    offered_of(db, &[Status::Available, Status::Connecting]).await
}

async fn offered_of(db: &Db, standing: &[Status]) -> sqlx::Result<Vec<(String, Tool)>> {
    let standing: Vec<&str> = standing.iter().map(|s| s.as_str()).collect();
    let rows: Vec<(String, SqlJson<Tool>)> = sqlx::query_as(
        "SELECT t.connection, t.definition FROM tools t JOIN connections c ON c.name = t.connection
         WHERE t.enabled AND c.enabled AND c.status IN (SELECT value FROM json_each($1)) ORDER BY t.connection, t.name",
    )
    .bind(SqlJson(&standing))
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|(c, t)| (c, t.0)).collect())
}

/// The offered tools the rules let `agent` use, each with its connection: as they stand now, or for while this device sleeps.
async fn allowed(state: &AppState, agent: Option<&str>, asleep: bool) -> anyhow::Result<Vec<(String, Tool)>> {
    let rules = state.policy.rules(&state.db).await?;
    let mut allowed = Vec::new();
    let offered = if asleep { offered_while_asleep(&state.db).await? } else { offered(&state.db).await? };
    for (connection, tool) in offered {
        if policy::allows(&rules, agent, &connection, &tool.name)? {
            allowed.push((connection, tool));
        }
    }
    Ok(allowed)
}

/// The names this device gives its tools, for agents reaching it through Tower (ADR 0008 decision 3): a tool keeps the name its service gave
/// it, unless another of this device's tools would have the same name; then each of those is `<connection>__<tool>`. Made from every tool
/// the device has, offered now or not, so a tool's name does not change with what is switched on or reachable.
pub struct Names {
    of: HashMap<(String, String), String>,
    by: HashMap<String, ToolName>,
}

impl Names {
    pub async fn read(db: &Db) -> sqlx::Result<Self> {
        let tools: Vec<(String, String)> =
            sqlx::query_as("SELECT connection, name FROM tools ORDER BY connection, name").fetch_all(db).await?;
        Ok(Self::of_tools(tools))
    }

    fn of_tools(tools: Vec<(String, String)>) -> Self {
        let mut qualified: HashSet<(String, String)> = HashSet::new();
        // Each round qualifies a tool whose name another has; a qualified name is unique, so it ends with every name unique.
        loop {
            let mut given: HashMap<String, Vec<&(String, String)>> = HashMap::new();
            for tool in &tools {
                let name = if qualified.contains(tool) { format!("{}{TOOL_SEPARATOR}{}", tool.0, tool.1) } else { tool.1.clone() };
                given.entry(name).or_default().push(tool);
            }
            let shared: Vec<(String, String)> = given
                .values()
                .filter(|alike| alike.len() > 1)
                .flatten()
                .filter(|t| !qualified.contains(**t))
                .map(|t| (*t).clone())
                .collect();
            if shared.is_empty() {
                let mut names = Self { of: HashMap::new(), by: HashMap::new() };
                for (name, alike) in given {
                    let (connection, tool) = alike[0].clone();
                    if let Ok(parsed) = ToolName::new(&connection, &tool) {
                        names.by.insert(name.clone(), parsed);
                        names.of.insert((connection, tool), name);
                    }
                }
                return names;
            }
            qualified.extend(shared);
        }
    }

    /// The name this device gives a tool of one of its connections.
    pub fn name(&self, connection: &str, tool: &str) -> Option<&str> {
        self.of.get(&(connection.to_owned(), tool.to_owned())).map(String::as_str)
    }

    /// Which tool a name is: one this device gave, or `<connection>__<tool>`, as its own endpoint names them and as an agent or Tower from
    /// before ADR 0008 does.
    /// The tool of this name; else the one whose name differs only in giving underscores for hyphens, as a client that allows no hyphen
    /// names it. Two such are neither.
    pub fn find(&self, name: &str) -> Result<ToolName, ToolNameError> {
        if let Some(tool) = self.by.get(name) {
            return Ok(tool.clone());
        }
        let plain = |s: &str| s.replace('-', "_");
        let mut alike = self.by.iter().filter(|(theirs, _)| plain(theirs) == plain(name));
        match (alike.next(), alike.next()) {
            (Some((_, tool)), None) => Ok(tool.clone()),
            _ => ToolName::parse(name),
        }
    }
}

/// How tools are named for whoever lists them.
#[derive(Clone, Copy)]
pub enum Naming {
    /// As agents see them through Tower: `Names`.
    Device,
    /// `<connection>__<tool>`, as this device's own MCP endpoint names them.
    Connection,
}

/// What this device offers whom, for Tower to list while it sleeps.
pub async fn offers(state: &AppState) -> anyhow::Result<Offers> {
    let named: Vec<String> = sqlx::query_scalar("SELECT DISTINCT agent FROM rules WHERE agent <> '*'").fetch_all(&state.db).await?;
    let mut agents = BTreeMap::new();
    for agent in named {
        let tools = offered_to(state, Some(&agent), true, Naming::Device).await?;
        agents.insert(agent, tools);
    }
    // No agent has an empty id, so only the rules for any agent apply to it.
    let (person, anyone) = (offered_to(state, None, true, Naming::Device).await?, offered_to(state, Some(""), true, Naming::Device).await?);
    // Which connection each is of, for those listed only: a tool switched off or refused is not named to Tower.
    let names = Names::read(&state.db).await?;
    let listed = person.iter().chain(&anyone).chain(agents.values().flatten());
    let tools = listed.filter_map(|t| Some((t.name.to_string(), names.find(&t.name).ok()?.to_string()))).collect();
    Ok(Offers { person, anyone, agents, tools })
}

/// The tools the agent in `headers` may use, named as `naming` says.
pub async fn offered_named(state: &AppState, headers: &HeaderMap, naming: Naming) -> anyhow::Result<Vec<Tool>> {
    offered_to(state, named(headers, AGENT_HEADER), false, naming).await
}

async fn offered_to(state: &AppState, agent: Option<&str>, asleep: bool, naming: Naming) -> anyhow::Result<Vec<Tool>> {
    let names = Names::read(&state.db).await?;
    Ok(allowed(state, agent, asleep)
        .await?
        .into_iter()
        .filter_map(|(connection, mut tool)| {
            tool.name = match naming {
                Naming::Device => names.name(&connection, &tool.name)?.to_owned(),
                Naming::Connection => ToolName::new(connection, tool.name.to_string()).ok()?.to_string(),
            }
            .into();
            Some(tool)
        })
        .collect())
}

/// What Tower says of a request in one of its headers.
fn named<'a>(headers: &'a HeaderMap, header: &str) -> Option<&'a str> {
    headers.get(header).and_then(|v| v.to_str().ok())
}

/// Why a tool could not be run.
#[derive(Debug, thiserror::Error)]
pub enum CallFailure {
    /// The caller asked for something that is not there or not allowed.
    #[error("{0}")]
    Invalid(String),
    /// The tool's service could not run it.
    #[error("{0}")]
    Failed(String),
}

fn unavailable(name: &ToolName) -> CallFailure {
    CallFailure::Invalid(format!("{name} is not available"))
}

/// Runs one tool, if it exists and is switched on, for the caller and agent Tower named in the request's `headers`, and logs the call.
pub async fn call(state: &AppState, name: &str, arguments: Option<JsonObject>, headers: &HeaderMap) -> Result<CallToolResult, CallFailure> {
    let (caller, agent) = (named(headers, CALLER_HEADER), named(headers, AGENT_HEADER));
    let names = Names::read(&state.db).await.map_err(|e| CallFailure::Failed(e.to_string()))?;
    let name = names.find(name).map_err(|e| CallFailure::Invalid(e.to_string()))?;
    match enabled(&state.db, &name.connection, &name.tool).await.map_err(|e| CallFailure::Failed(e.to_string()))? {
        Some(true) => {}
        // Whether it is switched off, refused by a rule or not there at all is the person's to know, not the agent's.
        None | Some(false) => return Err(unavailable(&name)),
    }
    let failed = |e: anyhow::Error| CallFailure::Failed(format!("checking the rules: {e:#}"));
    let rules = state.policy.rules(&state.db).await.map_err(failed)?;
    if !policy::allows(&rules, agent, &name.connection, &name.tool).map_err(failed)? {
        crate::calls::record(&state.db, &name.connection, &name.tool, caller, agent, None, Outcome::Denied).await;
        return Err(unavailable(&name));
    }
    if state.activity.stopped() {
        crate::calls::record(&state.db, &name.connection, &name.tool, caller, agent, None, Outcome::Stopped).await;
        return Err(unavailable(&name));
    }
    let detail = state.links.about(&name.connection, &name.tool, arguments.as_ref());
    let _listed = state.activity.begin(&name.connection, &name.tool, agent, detail.as_deref());
    let Some(result) = state.activity.until_stopped(state.links.call(&name.connection, &name.tool, arguments, caller, agent)).await else {
        let outcome = Outcome::Failed("stopped while it ran".to_owned());
        crate::calls::record(&state.db, &name.connection, &name.tool, caller, agent, detail.as_deref(), outcome).await;
        // Said, unlike the reason for a refusal: part of it may have been done.
        return Err(CallFailure::Failed(format!("{name} was stopped before it finished")));
    };
    let outcome = match &result {
        Ok(answer) if answer.is_error == Some(true) => {
            Outcome::Failed(answer.content.iter().filter_map(|c| c.as_text()).map(|t| t.text.as_str()).collect::<Vec<_>>().join(" "))
        }
        Ok(_) => Outcome::Ok,
        Err(e) => Outcome::Failed(e.to_string()),
    };
    crate::calls::record(&state.db, &name.connection, &name.tool, caller, agent, detail.as_deref(), outcome).await;
    result.map_err(|e| CallFailure::Failed(e.to_string()))
}

/// `GET /api/tools/offered`: what Tower lists for this device to the agent it names.
pub async fn offered_route(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<OfferedTools>> {
    Ok(Json(OfferedTools { tools: offered_named(&state, &headers, Naming::Device).await? }))
}

/// `POST /api/tools/call`: one tool, outside any MCP session, for Tower. The caller and the agent come in its headers.
pub async fn call_route(State(state): State<AppState>, headers: HeaderMap, Json(call): Json<ToolCall>) -> ApiResult<Json<CallToolResult>> {
    match self::call(&state, &call.name, call.arguments, &headers).await {
        Ok(result) => Ok(Json(result)),
        Err(CallFailure::Invalid(e)) => Err(ApiError::BadRequest(e)),
        Err(CallFailure::Failed(e)) => Err(ApiError::BadGateway(e)),
    }
}

/// Whether a connection has the tool, and whether both are switched on.
pub async fn enabled(db: &Db, connection: &str, tool: &str) -> sqlx::Result<Option<bool>> {
    sqlx::query_scalar(
        "SELECT t.enabled AND c.enabled FROM tools t JOIN connections c ON c.name = t.connection WHERE t.connection = $1 AND t.name = $2",
    )
    .bind(connection)
    .bind(tool)
    .fetch_optional(db)
    .await
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    detail: Detail,
    connection: Option<String>,
}

/// `name` is just where a tool lives; `summary` adds what it is and may do; `full` adds the schemas needed to call it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Detail {
    Name,
    #[default]
    Summary,
    Full,
}

/// `GET /api/tools`: every tool for the person, switched off ones too; for an agent, those it may use.
pub async fn list(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<ListQuery>) -> ApiResult<Json<Value>> {
    let offered: Option<HashSet<(String, String)>> = match named(&headers, AGENT_HEADER) {
        Some(agent) => Some(allowed(&state, Some(agent), false).await?.into_iter().map(|(c, t)| (c, t.name.into_owned())).collect()),
        None => None,
    };
    let rows: Vec<(String, SqlJson<Tool>, String, bool)> = sqlx::query_as(
        "SELECT connection, definition, definition_hash, enabled FROM tools WHERE $1 IS NULL OR connection = $1 ORDER BY connection, name",
    )
    .bind(&query.connection)
    .fetch_all(&state.db)
    .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .filter(|(connection, tool, ..)| {
            offered.as_ref().is_none_or(|offered| offered.contains(&(connection.clone(), tool.name.to_string())))
        })
        .map(|(connection, SqlJson(tool), hash, enabled)| {
            // `enabled` at every detail: a switch changes what this returns, which is how a client sees it.
            let mut entry = json!({ "connection": connection, "tool": tool.name, "enabled": enabled });
            if query.detail != Detail::Name {
                entry["title"] = json!(tool.title);
                entry["description"] = json!(tool.description);
                entry["annotations"] = json!(tool.annotations);
                entry["definition_hash"] = json!(hash);
            }
            if query.detail == Detail::Full {
                entry["input_schema"] = json!(tool.input_schema);
                entry["output_schema"] = json!(tool.output_schema);
            }
            entry
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

/// `{"connection": "calendar", "tools": {"some_tool": false}}`. A tool switched off is not offered and a call to it is refused; the tool
/// itself is kept, so switching it on again restores it.
#[derive(Debug, Deserialize)]
pub struct Switch {
    connection: String,
    tools: BTreeMap<String, bool>,
}

pub async fn switch(State(state): State<AppState>, Json(req): Json<Switch>) -> ApiResult<StatusCode> {
    let mut tx = crate::store::writing(&state.db).await?;
    for (tool, enabled) in &req.tools {
        let found = sqlx::query("UPDATE tools SET enabled = $3 WHERE connection = $1 AND name = $2")
            .bind(&req.connection)
            .bind(tool)
            .bind(enabled)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if found == 0 {
            return Err(ApiError::BadRequest(format!("{:?} has no tool {tool:?}", req.connection)));
        }
    }
    tx.commit().await?;
    state.signals.catalog.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_named_with_underscores_for_its_hyphens_is_found_unless_two_are() {
        let tool = |c: &str, t: &str| ToolName { connection: c.into(), tool: t.into() };
        let by = HashMap::from([
            ("get-weather".to_owned(), tool("weather", "get-weather")),
            ("a-b".to_owned(), tool("x", "a-b")),
            ("a_b".to_owned(), tool("y", "a_b")),
        ]);
        let names = Names { of: HashMap::new(), by };
        assert_eq!(names.find("get_weather").unwrap(), tool("weather", "get-weather"));
        assert_eq!(names.find("a_b").unwrap(), tool("y", "a_b"), "its own name first");
        assert!(names.find("a_c").is_err());
    }

    fn tool(name: &str, description: &str) -> Tool {
        serde_json::from_value(serde_json::json!({ "name": name, "description": description, "inputSchema": { "type": "object" } }))
            .unwrap()
    }

    /// A device opens its connections together, each reading its tools at once, as a phone does on each link: none is refused because
    /// another wrote first ("database is locked"), which left it failed and its tools off the list.
    #[tokio::test]
    async fn connections_that_open_together_all_keep_their_tools() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::open(&dir.path().join("pilot.db")).await.unwrap();
        let names: Vec<String> = (0..8).map(|i| format!("c{i}")).collect();
        for name in &names {
            sqlx::query("INSERT INTO connections (name, url, auth, secrets) VALUES ($1, 'http://x', '{}', x'')")
                .bind(name)
                .execute(&db)
                .await
                .unwrap();
        }
        for round in 0..10 {
            let all = names.iter().map(|name| {
                let (db, name) = (db.clone(), name.clone());
                tokio::spawn(async move { replace(&db, &name, vec![tool("t", &format!("round {round}"))]).await })
            });
            for done in futures_util::future::join_all(all).await {
                done.unwrap().expect("each connection's tools are kept");
            }
        }
    }

    /// A device names its tools for Tower uniquely (ADR 0008 decision 3): a tool keeps its service's name, and only where two would share
    /// one is each `<connection>__<tool>`; a name is taken back in either form.
    #[test]
    fn a_device_names_its_tools_uniquely_and_takes_back_either_form() {
        let tools = |all: &[(&str, &str)]| all.iter().map(|(c, t)| (c.to_string(), t.to_string())).collect::<Vec<_>>();
        let names = Names::of_tools(tools(&[
            ("health", "daily"),
            ("archive", "history_list"),
            ("retro", "history_list"),
            ("life", "goal__create"),
        ]));
        assert_eq!(names.name("health", "daily"), Some("daily"));
        assert_eq!(names.name("archive", "history_list"), Some("archive__history_list"), "two share it: neither is lost");
        assert_eq!(names.name("retro", "history_list"), Some("retro__history_list"));
        assert_eq!(names.name("life", "goal__create"), Some("goal__create"), "a service's own name may hold the separator");
        let found = |name: &str| names.find(name).map(|t| (t.connection, t.tool)).ok();
        assert_eq!(found("daily"), Some(("health".into(), "daily".into())));
        assert_eq!(found("retro__history_list"), Some(("retro".into(), "history_list".into())));
        assert_eq!(found("goal__create"), Some(("life".into(), "goal__create".into())));
        assert_eq!(found("health__daily"), Some(("health".into(), "daily".into())), "as named before, and by this device's own endpoint");
        assert_eq!(found("history_list"), None, "shared, so not given alone");

        // A name given alone that reads as another tool's qualified name is qualified too: every name stays one tool's.
        let names = Names::of_tools(tools(&[("a", "x"), ("b", "x"), ("c", "a__x")]));
        let given: HashSet<&str> = ["a", "b", "c"].iter().zip(["x", "x", "a__x"]).filter_map(|(c, t)| names.name(c, t)).collect();
        assert_eq!(given.len(), 3, "{given:?}");
        assert_eq!(names.name("c", "a__x"), Some("c__a__x"));
    }

    /// Agents are told to list their tools again only when what they see changed: rereading the same tools is not a change.
    #[tokio::test]
    async fn rereading_the_same_tools_is_not_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::open(&dir.path().join("pilot.db")).await.unwrap();
        sqlx::query("INSERT INTO connections (name, url, auth, secrets) VALUES ('broker', 'http://x', '{}', x'')")
            .execute(&db)
            .await
            .unwrap();

        assert!(replace(&db, "broker", vec![tool("a", "one")]).await.unwrap(), "the first read makes it available");
        assert!(!replace(&db, "broker", vec![tool("a", "one")]).await.unwrap(), "the same tools again");
        assert!(replace(&db, "broker", vec![tool("a", "one, defined anew")]).await.unwrap(), "a tool defined anew");
        assert!(replace(&db, "broker", vec![tool("a", "one, defined anew"), tool("b", "two")]).await.unwrap(), "a tool added");
        assert!(replace(&db, "broker", vec![tool("b", "two")]).await.unwrap(), "a tool gone");
        sqlx::query("UPDATE connections SET status = 'failed' WHERE name = 'broker'").execute(&db).await.unwrap();
        assert!(replace(&db, "broker", vec![tool("b", "two")]).await.unwrap(), "available again");
    }

    /// Told while it opens, as a link that lasts a moment is, what a device offers while it sleeps keeps what it read before.
    #[tokio::test]
    async fn a_connection_still_opening_is_offered_while_asleep_with_what_it_last_read() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::open(&dir.path().join("pilot.db")).await.unwrap();
        for name in ["open", "opening", "refused"] {
            sqlx::query("INSERT INTO connections (name, url, auth, secrets) VALUES ($1, 'http://x', '{}', x'')")
                .bind(name)
                .execute(&db)
                .await
                .unwrap();
            replace(&db, name, vec![tool("t", "one")]).await.unwrap();
        }
        sqlx::query("UPDATE connections SET status = 'connecting' WHERE name = 'opening'").execute(&db).await.unwrap();
        sqlx::query("UPDATE connections SET status = 'unavailable' WHERE name = 'refused'").execute(&db).await.unwrap();
        let of = |listed: Vec<(String, Tool)>| listed.into_iter().map(|(c, _)| c).collect::<Vec<_>>();
        assert_eq!(of(offered(&db).await.unwrap()), ["open"], "now: only what is open");
        assert_eq!(
            of(offered_while_asleep(&db).await.unwrap()),
            ["open", "opening"],
            "asleep: and what is opening, never what was refused"
        );
    }
}
