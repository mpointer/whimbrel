//! Connectors (M3.3 Task 7): the Node MCP servers Whimbrel runs to read a Google Calendar.
//!
//! Each connector runs as `node <connector>/dist/index.js` with the account's access token in an
//! environment variable. The child is kept running between polls (see `pool`) and reused, instead of
//! spawned for every call; it is replaced when the token changes, crashes or hangs, and stopped when
//! idle or at exit. Nothing about the connector protocol lives here:
//! the request and the decoding are `api::connectors::calendar`'s.

pub mod accounts;
pub mod calendar;
pub mod gmail;
pub mod google_disconnect;
pub mod kept_accounts;
pub mod google_client;
pub mod node;
pub mod pool;
pub mod write;
