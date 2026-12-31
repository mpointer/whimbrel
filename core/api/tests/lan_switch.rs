//! The network-server switch is process-wide, so it is tested alone in its own process.

use std::sync::Arc;

use api::routing::build_chain;
use api::RoutingConfig;
use llm::{HostedGate, Provider};

#[test]
fn turning_the_switch_off_puts_a_network_server_back_behind_the_gate() {
    let routing = |sensitive| RoutingConfig {
        preferred_provider: "custom".into(),
        custom_base_url: "http://192.168.1.9:8080".into(),
        custom_model: "my-model".into(),
        sensitive,
        ..RoutingConfig::default()
    };
    let gate: Arc<dyn HostedGate> = Arc::new(llm::guard::RefuseAllHosted);
    let server = |sensitive| {
        build_chain("gemma4:12b", &routing(sensitive), &gate).into_iter().find(|l| l.model == "my-model")
    };

    assert_eq!(server(true).map(|l| l.provider), Some(Provider::CustomLocal), "on by default");

    llm::set_lan_server_is_local(false);
    assert!(server(true).is_none(), "nothing for a request that must stay local");
    let link = server(false).expect("still the first choice otherwise");
    assert_eq!(link.provider, Provider::Custom);
    assert!(matches!(link.client.complete("a prompt"), Err(llm::LlmError::Refused(_))), "behind the gate");
}
