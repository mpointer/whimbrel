//! Whimbrel relay: routes public TLS connections to users' computers by
//! server name, without decrypting them.
//!
//! A computer holds a tunnel (TLS to the control address, then yamux) for its label. A public
//! connection to `<label>.<RELAY_DOMAIN>` is matched by the ClientHello's server name and its raw
//! bytes are piped through a new yamux stream. The TLS session ends on the computer.

pub mod config;
pub mod limits;
pub mod mux;
pub mod proxy;
pub mod registry;
pub mod server;
pub mod sni;
pub mod ticket;

#[cfg(feature = "test-tap")]
pub mod tap;

pub use config::{control_tls_from_pem, Config, ConfigError};
pub use registry::{Registry, TunnelHandle};
pub use server::{run, Listeners, Relay};
