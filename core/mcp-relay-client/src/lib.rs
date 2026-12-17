//! The computer's end of the MCP relay.
//!
//! Cloud MCP clients such as claude.ai reach this computer at `https://<label>.mcp.whimbrelapp.com`.
//! The relay on Fly.io reads only the TLS server name and pipes the encrypted bytes over a tunnel
//! that this crate holds open from the computer. TLS ends here, and each decrypted connection is
//! served by the router from `mcp_server::build_remote_router`.
//!
//! [`start`] returns a [`RelayHandle`]: [`RelayHandle::status`] for the app's display,
//! [`RelayHandle::update`] for a new certificate, ticket or label (and to reconnect at once after a
//! wake or a network change), [`RelayHandle::stop`] to close the tunnel. Dropping the handle stops it.
//!
//! The app also needs a label, a ticket and a certificate from the Whimbrel Worker before it can start
//! the tunnel. [`WorkerClient`] makes those calls (`/v1/mcp-relay/...`), and [`acme::issue_cert`] gets
//! the certificate by ACME with a DNS-01 challenge answered through the Worker. The Mac reaches them
//! through `core/ffi`; the Windows app calls them directly.
//!
//! Builds on macOS, Windows and Linux. TLS is rustls with the ring provider.

pub mod acme;
mod mux;
mod proof;
mod tls;
mod tunnel;
mod worker;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use zeroize::Zeroizing;

pub use rustls::RootCertStore;
pub use tls::LABEL_DOMAIN;
pub use worker::{RelayError, RelayTicket, WorkerClient};

/// What the tunnel needs. No `Debug`: it holds the private key and the ticket.
#[derive(Clone)]
pub struct RelayConfig {
    /// The relay's control address, `host:port` (production: `relay.whimbrelapp.com:8443`). The
    /// host is also the name its TLS certificate is checked against.
    pub control_addr: String,
    /// This computer's label: it is served as `<label>.mcp.whimbrelapp.com`.
    pub label: String,
    /// PEM certificate chain for `<label>.mcp.whimbrelapp.com`, leaf first.
    pub cert_chain_pem: String,
    /// PEM private key for the leaf certificate.
    pub key_pem: Zeroizing<String>,
    /// The signed ticket that lets this computer hold the tunnel for `label`.
    pub ticket: String,
    /// When the ticket expires (Unix seconds).
    pub ticket_exp_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayStatus {
    /// Stopped.
    Off,
    /// Dialling the relay for the first time (or after a new label or address).
    Connecting,
    /// The tunnel is up and public connections are served.
    Connected,
    /// The relay could not be reached or the connection dropped; it retries with backoff.
    /// `reason` is plain words with no secrets.
    Offline { reason: String },
    /// The ticket ran out and no new one has come. Waits for [`RelayHandle::update`].
    TicketExpired,
    /// The certificate or key could not be used. Waits for [`RelayHandle::update`].
    CertificateProblem { reason: String },
}

/// Settings production leaves at their defaults; the tests shorten the backoff and bring their
/// own certificate authority for the relay's control address.
#[derive(Clone)]
pub struct Options {
    /// Roots that check the relay's control certificate. `None`: the public web roots.
    pub control_roots: Option<Arc<RootCertStore>>,
    /// First reconnect delay; it doubles up to `backoff_max`, each with ±20% jitter.
    pub backoff_first: Duration,
    pub backoff_max: Duration,
    /// The backoff starts over only after a tunnel has stayed up this long (default 30 s), so a
    /// relay that accepts and then closes at once is not dialled in a tight loop.
    pub backoff_reset_after: Duration,
    /// Public connections served at once (default 64). Past this, a new connection is dropped;
    /// the tunnel and the connections already open carry on.
    pub max_streams: usize,
}

/// The default for [`Options::max_streams`].
pub const DEFAULT_MAX_STREAMS: usize = 64;

impl Default for Options {
    fn default() -> Self {
        Options {
            control_roots: None,
            backoff_first: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            backoff_reset_after: Duration::from_secs(30),
            max_streams: DEFAULT_MAX_STREAMS,
        }
    }
}

/// A running tunnel client. Dropping it stops the client.
pub struct RelayHandle {
    shared: Arc<tunnel::Shared>,
    cmds: mpsc::UnboundedSender<RelayConfig>,
}

impl RelayHandle {
    /// Applies a new configuration:
    /// - a new certificate with the same ticket is swapped in; the tunnel stays up;
    /// - a new ticket for the same label is sent to the relay as a renewal on the live tunnel,
    ///   and only if the relay refuses it does the client reconnect;
    /// - a new control address reconnects. A new label reconnects too, but the router's Host
    ///   check is fixed to the label it was built for: for a new label, `stop` this handle and
    ///   `start` a new one with a router built for the new label name;
    /// - the same configuration again is the app's sign of a wake or a network change. While
    ///   offline it resets the backoff and reconnects at once; while connected it probes the
    ///   tunnel by renewing the current ticket, and reconnects at once if the relay does not
    ///   answer within 5 s (a link left half-open by sleep).
    ///
    /// Without any update, TCP keepalive (30 s idle, then a probe every 10 s) notices a dead
    /// link in about a minute.
    pub fn update(&self, cfg: RelayConfig) {
        if !self.shared.is_stopped() {
            let _ = self.cmds.send(cfg);
        }
    }

    pub fn status(&self) -> RelayStatus {
        self.shared.status()
    }

    /// Closes the tunnel and its control stream, ends the tasks and sets `Off`.
    pub fn stop(&self) {
        self.shared.stop();
    }
}

impl Drop for RelayHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts the tunnel client. Call from within a tokio runtime. `router` is built once and
/// cloned for each connection (its MCP sessions live inside it).
pub fn start(cfg: RelayConfig, router: axum::Router) -> RelayHandle {
    start_with(cfg, router, Options::default())
}

/// [`start`] with non-default [`Options`].
pub fn start_with(cfg: RelayConfig, router: axum::Router, options: Options) -> RelayHandle {
    let shared = tunnel::Shared::new();
    let (cmds_tx, cmds) = mpsc::unbounded_channel();
    let cert = Arc::new(tls::LabelCert::new());
    let supervisor = tunnel::Supervisor {
        shared: Arc::clone(&shared),
        cmds,
        cfg,
        acceptor: TlsAcceptor::from(tls::public_server_config(Arc::clone(&cert))),
        cert,
        control_tls: tls::control_client_config(options.control_roots),
        router,
        backoff: tunnel::Backoff::new(options.backoff_first, options.backoff_max),
        backoff_reset_after: options.backoff_reset_after,
        stream_slots: Arc::new(tokio::sync::Semaphore::new(options.max_streams.max(1))),
    };
    tokio::spawn(supervisor.run());
    RelayHandle { shared, cmds: cmds_tx }
}
