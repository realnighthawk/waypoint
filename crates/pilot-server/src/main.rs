//! Pilot for Linux: the core with the MCP servers the person connects (ADR 0010). A Pilot of your own calls `serve` with its adapters.

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    pilot_server::serve(Vec::new()).await
}
