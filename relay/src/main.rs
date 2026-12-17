//! The relay binary: reads its settings from the environment and serves until a listener fails.
//! All the logic is in the library (`whimbrel_relay::run`) so tests can run it in-process.

use whimbrel_relay::{run, Config, Listeners};

#[tokio::main]
async fn main() {
    let cfg = match Config::from_env() {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("whimbrel-relay: {e}");
            std::process::exit(2);
        }
    };
    let bind = |addr| async move {
        tokio::net::TcpListener::bind(addr).await.unwrap_or_else(|e| {
            eprintln!("whimbrel-relay: cannot listen on {addr}: {e}");
            std::process::exit(2);
        })
    };
    let listeners = Listeners { public: bind(cfg.public_addr).await, control: bind(cfg.control_addr).await };
    eprintln!(
        "whimbrel-relay: public {} control {} domain {}",
        cfg.public_addr, cfg.control_addr, cfg.domain
    );
    if let Err(e) = run(cfg, listeners).await {
        eprintln!("whimbrel-relay: stopped: {e}");
        std::process::exit(1);
    }
}
