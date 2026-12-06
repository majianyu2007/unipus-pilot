//! unipus-pilot library API.
//!
//! Two entry points are intentional:
//! - typed modules (`api`, `model`, `answer`, ...) for Rust callers
//! - [`engine::Engine::dispatch`] — shared by JSONL, MCP stdio and loopback HTTP.
//!   Keep business logic behind `dispatch` so the adapters stay in sync.

pub mod ai;
pub mod answer;
pub mod api;
pub mod app;
pub mod audio;
pub mod auth;
pub mod catalog;
pub mod crypto;
pub mod discussion;
pub mod engine;
pub mod fill;
pub mod http;
pub mod local_api;
pub mod mcp;
pub mod media;
pub mod model;
pub mod runner;
pub mod submit;
pub mod tts;
pub mod ui;

pub use engine::{Config, Engine, EngineError};
pub mod study;
