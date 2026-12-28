//! Pilot's core: a device's tool interface (ADR 0001). It turns what its adapters bring in into tools, and holds their credentials. It
//! knows only its adapters and Tower. A flavour (ADR 0003) is this library with adapters, settings and packaging: `pilot-server`.

pub mod activity;
pub mod adapter;
pub mod api;
pub mod apps;
pub mod calls;
pub mod connections;
pub mod events;
pub mod icons;
pub mod interface;
pub mod link;
pub mod links;
pub mod login;
pub mod mcp;
pub mod oauth;
pub mod person;
pub mod policy;
/// Sealing, shared with Tower.
pub mod secrets {
    pub use common::seal::*;
}
pub mod services;
pub mod sessions;
pub mod store;
pub mod tools;
pub mod wake;
