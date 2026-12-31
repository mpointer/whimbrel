//! Settings-sourced routing/governance configuration for one LLM call, and the
//! provider chain built from it. Moved verbatim from `core/ffi` (M3.0); the only
//! change is that the C-string entry point became [`RoutingConfig::from_json`] over a
//! plain `Option<&str>`, with `core/ffi` keeping a one-line pointer adapter.

use std::sync::Arc;

use llm::guard::HostedGate;

/// Decoded from the shell's `routing_config_json` (sub-project 2's Settings UI — see
/// docs/superpowers/specs/2026-07-27-settings-ui-routing-design.md). All fields but
/// `preferred_provider`/`preferred_model` are optional — the shell always sends *some*
/// current selection (defaulting to Ollama, before Settings has ever been touched), but
/// key/cap fields are frequently absent (no key saved yet, cap left at its conservative
/// built-in default). This JSON, sourced from the shell's keychain-backed Settings, is
/// the only way a hosted link is ever added to the chain.
///
/// `Debug` is written by hand (below) so the API keys and the Whimbrel ID token, a
/// bearer token that spends the user's prepaid credit, never reach a log.
#[derive(Clone)]
pub struct RoutingConfig {
    pub anthropic_key: Option<String>,
    pub openai_key: Option<String>,
    pub google_key: Option<String>,
    /// The TypeSafe key Reply Priorities already uses; enables the calendar title check.
    pub typesafe_key: Option<String>,
    pub user_daily_cap_cents: Option<i64>,
    pub global_daily_cap_cents: Option<i64>,
    pub sensitive: bool,
    pub preferred_provider: String,
    pub preferred_model: String,
    pub custom_instructions: String,
    pub daily_digest_instructions: String,
    pub weekly_digest_instructions: String,
    pub profile: String,
    /// Light tasks (titles, topic names, profile suggestions) use the cheapest model the
    /// user has instead of the preferred one. Default on; off restores one chain for all.
    pub cheap_first: bool,
    /// Whether Ollama is a link at all. Off drops it from every chain except sensitive
    /// mode, where local is the whole point. Default on, matching every existing install.
    pub use_local_model: bool,
    pub openrouter_key: Option<String>,
    /// The user's OpenRouter model pick, also the light-tier model there. Empty means
    /// none picked yet: OpenRouter is then left out of light chains, and out of the
    /// standard chain too, since there is no fallback model to substitute.
    pub openrouter_model: String,
    /// Prices cached from OpenRouter's model list when the pick was made, keyed by model
    /// id, cents per 1K input and output. Handed to `llm::set_price_overrides` on parse.
    pub openrouter_prices: std::collections::HashMap<String, (f64, f64)>,
    /// BCP 47 tag AI output is written in. "" (the default, and en-US with the English
    /// model) adds no language line, so prompts stay byte-identical. Device-local.
    pub output_language: String,
    /// The Ollama model the shell streams with, when it says (`"ollama_model"` in the JSON;
    /// Windows sets it). An Ollama cloud model here is hosted (`llm::is_ollama_cloud_model`):
    /// local-only mode then refuses rather than stream to it, and the destination line says it
    /// leaves the computer. Empty when the shell does not say.
    pub ollama_model: String,
    /// The signed-in user's Google ID token and this device's public key, for Whimbrel AI.
    /// Both must be set for the Whimbrel link to exist; the shell refreshes the token.
    /// (Parsed field by field in [`RoutingConfig::from_json`], so a missing or wrong-typed
    /// value is `None`, the effect `#[serde(default)]` would have.)
    pub whimbrel_id_token: Option<String>,
    pub whimbrel_device_key: Option<String>,
    /// The calendar the shell holds, for a schedule question ("what do I have tomorrow?"). `None`
    /// when the shell sends none (the Ask is then exactly what it was). Read from the `calendar`
    /// object of this call's routing JSON; see [`llm::calendar_ask::CalendarSnapshot`]. Never logged.
    pub calendar: Option<llm::calendar_ask::CalendarSnapshot>,
    /// The user's own OpenAI-compatible server (`preferred_provider` `"custom"`): its address,
    /// the model it runs and its key, if it wants one. All three stay on this device. They make
    /// a link only while `"custom"` is preferred, never a silent fallback.
    pub custom_base_url: String,
    pub custom_model: String,
    pub custom_api_key: Option<String>,
    /// The custom server's context window in tokens, as the user set it: sizes an Ask only when the server
    /// reports none itself (`hosted_models::custom_context_window`). `None` when unset, zero or not a number.
    pub custom_context_tokens: Option<usize>,
}

/// Prints `Some("<redacted>")` for a set secret, so a log still shows which are set.
fn redacted(secret: &Option<String>) -> Option<&'static str> {
    secret.as_ref().map(|_| "<redacted>")
}

impl std::fmt::Debug for RoutingConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoutingConfig")
            .field("anthropic_key", &redacted(&self.anthropic_key))
            .field("openai_key", &redacted(&self.openai_key))
            .field("google_key", &redacted(&self.google_key))
            .field("typesafe_key", &redacted(&self.typesafe_key))
            .field("user_daily_cap_cents", &self.user_daily_cap_cents)
            .field("global_daily_cap_cents", &self.global_daily_cap_cents)
            .field("sensitive", &self.sensitive)
            .field("preferred_provider", &self.preferred_provider)
            .field("preferred_model", &self.preferred_model)
            .field("custom_instructions", &self.custom_instructions)
            .field("daily_digest_instructions", &self.daily_digest_instructions)
            .field("weekly_digest_instructions", &self.weekly_digest_instructions)
            .field("profile", &self.profile)
            .field("cheap_first", &self.cheap_first)
            .field("use_local_model", &self.use_local_model)
            .field("openrouter_key", &redacted(&self.openrouter_key))
            .field("openrouter_model", &self.openrouter_model)
            .field("openrouter_prices", &self.openrouter_prices)
            .field("output_language", &self.output_language)
            .field("ollama_model", &self.ollama_model)
            .field("whimbrel_id_token", &redacted(&self.whimbrel_id_token))
            .field("whimbrel_device_key", &redacted(&self.whimbrel_device_key))
            .field("calendar", &self.calendar.as_ref().map(|c| (c.connected, c.events.len())))
            // A mistyped address can hold a password, so only an address that parsed is shown.
            .field("custom_base_url", &llm::CustomServer::parse(&self.custom_base_url).ok().map(|s| s.base_url().to_string()))
            .field("custom_model", &self.custom_model)
            .field("custom_api_key", &redacted(&self.custom_api_key))
            .field("custom_context_tokens", &self.custom_context_tokens)
            .finish()
    }
}

impl Default for RoutingConfig {
    /// "Ollama-only, no caps configured, not sensitive" — this app's state before
    /// Settings has ever been touched.
    fn default() -> Self {
        RoutingConfig {
            anthropic_key: None,
            openai_key: None,
            google_key: None,
            typesafe_key: None,
            user_daily_cap_cents: None,
            global_daily_cap_cents: None,
            sensitive: false,
            preferred_provider: "ollama".to_string(),
            preferred_model: String::new(),
            custom_instructions: String::new(),
            daily_digest_instructions: String::new(),
            weekly_digest_instructions: String::new(),
            profile: String::new(),
            cheap_first: true,
            use_local_model: true,
            openrouter_key: None,
            openrouter_model: String::new(),
            openrouter_prices: std::collections::HashMap::new(),
            output_language: String::new(),
            ollama_model: String::new(),
            whimbrel_id_token: None,
            whimbrel_device_key: None,
            calendar: None,
            custom_base_url: String::new(),
            custom_model: String::new(),
            custom_api_key: None,
            custom_context_tokens: None,
        }
    }
}

impl RoutingConfig {
    /// A missing (`None`) or malformed JSON string degrades to [`Default`] — the same
    /// as an empty object `{}` would — keeping every existing call site (including
    /// `core/ffi`'s `#[ignore]`d real-provider tests) working by passing nothing.
    ///
    /// Deliberately parsed field-by-field via `serde_json::Value` rather than
    /// `#[derive(Deserialize)]`: a single wrong-typed field (say `"sensitive":"yes"`)
    /// must degrade *that field* to its default, not reject the whole config. A derive
    /// would fail the entire parse and silently turn a user's hosted-provider setup
    /// into Ollama-only. Keep it this way.
    pub fn from_json(routing_config_json: Option<&str>) -> RoutingConfig {
        let default = RoutingConfig::default();
        let Some(raw) = routing_config_json else {
            return default;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) else {
            return default;
        };
        let openrouter_prices: std::collections::HashMap<String, (f64, f64)> = v
            .get("openrouter_prices")
            .and_then(|x| x.as_object())
            .map(|map| {
                map.iter()
                    .filter_map(|(model, price)| {
                        let input = price.get("in")?.as_f64()?;
                        let output = price.get("out")?.as_f64()?;
                        Some((model.clone(), (input, output)))
                    })
                    .collect()
            })
            .unwrap_or_default();
        llm::set_price_overrides(openrouter_prices.clone());
        // Only the switches are kept process-wide from a routing JSON: they are the user's
        // settings, the same in every call. The streamed Ollama model is per call (see
        // `streamed_may_receive_google_data`); a background call must not change it.
        set_limited_use_settings(LimitedUseSettings {
            policy: LimitedUseSettings::from_routing_json(&v).policy,
            ..limited_use_settings()
        });
        RoutingConfig {
            anthropic_key: v
                .get("anthropic_key")
                .and_then(|x| x.as_str())
                .map(String::from),
            openai_key: v
                .get("openai_key")
                .and_then(|x| x.as_str())
                .map(String::from),
            google_key: v
                .get("google_key")
                .and_then(|x| x.as_str())
                .map(String::from),
            typesafe_key: v
                .get("typesafe_key")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(String::from),
            user_daily_cap_cents: v.get("user_daily_cap_cents").and_then(|x| x.as_i64()),
            global_daily_cap_cents: v.get("global_daily_cap_cents").and_then(|x| x.as_i64()),
            sensitive: v
                .get("sensitive")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            preferred_provider: v
                .get("preferred_provider")
                .and_then(|x| x.as_str())
                .map(String::from)
                .unwrap_or_else(|| "ollama".to_string()),
            preferred_model: v
                .get("preferred_model")
                .and_then(|x| x.as_str())
                .map(String::from)
                .unwrap_or_default(),
            custom_instructions: v
                .get("custom_instructions")
                .and_then(|x| x.as_str())
                .map(String::from)
                .unwrap_or_default()
                .trim()
                .to_string(),
            daily_digest_instructions: v
                .get("daily_digest_instructions")
                .and_then(|x| x.as_str())
                .map(String::from)
                .unwrap_or_default()
                .trim()
                .to_string(),
            weekly_digest_instructions: v
                .get("weekly_digest_instructions")
                .and_then(|x| x.as_str())
                .map(String::from)
                .unwrap_or_default()
                .trim()
                .to_string(),
            profile: v
                .get("profile")
                .and_then(|x| x.as_str())
                .map(String::from)
                .unwrap_or_default()
                .trim()
                .to_string(),
            cheap_first: v
                .get("cheap_first")
                .and_then(|x| x.as_bool())
                .unwrap_or(default.cheap_first),
            use_local_model: v
                .get("use_local_model")
                .and_then(|x| x.as_bool())
                .unwrap_or(default.use_local_model),
            openrouter_key: v
                .get("openrouter_key")
                .and_then(|x| x.as_str())
                .map(String::from),
            openrouter_model: v
                .get("openrouter_model")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .map(String::from)
                .unwrap_or_default(),
            openrouter_prices,
            output_language: v
                .get("output_language")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .map(String::from)
                .unwrap_or_default(),
            ollama_model: v.get("ollama_model").and_then(|x| x.as_str()).map(str::trim).map(String::from).unwrap_or_default(),
            whimbrel_id_token: v
                .get("whimbrel_id_token")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(String::from),
            whimbrel_device_key: v
                .get("whimbrel_device_key")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(String::from),
            calendar: v.get("calendar").and_then(parse_calendar),
            custom_base_url: v.get("custom_base_url").and_then(|x| x.as_str()).map(str::trim).map(String::from).unwrap_or_default(),
            custom_model: v.get("custom_model").and_then(|x| x.as_str()).map(str::trim).map(String::from).unwrap_or_default(),
            custom_api_key: v
                .get("custom_api_key")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(String::from),
            custom_context_tokens: v
                .get("custom_context_tokens")
                .and_then(|x| x.as_u64())
                .filter(|&n| n > 0)
                .and_then(|n| usize::try_from(n).ok()),
        }
    }

    /// The user's own server and the model it runs, when it is the preferred provider and both
    /// are set.
    fn custom_server(&self) -> Option<(llm::CustomServer, &str)> {
        if self.preferred_provider != "custom" {
            return None;
        }
        let model = [self.preferred_model.trim(), self.custom_model.trim()].into_iter().find(|m| !m.is_empty())?;
        Some((llm::CustomServer::parse(&self.custom_base_url).ok()?, model))
    }

    /// [`llm::Provider::CustomLocal`] or [`llm::Provider::Custom`] when the user's own server is
    /// the preferred provider and set up; `None` otherwise, and the default order applies.
    pub fn custom_provider(&self) -> Option<llm::Provider> {
        self.custom_server().map(|(server, model)| server.provider_for(model))
    }

    /// The user's own server's context window for sizing an Ask: what the server reports for its model, else the
    /// user's [`RoutingConfig::custom_context_tokens`]. `None` when it isn't preferred or set up. Asks the server (blocking,
    /// a few seconds at most, kept for a while: `hosted_models::custom_context_window`).
    pub(crate) fn custom_context_window(&self) -> Option<usize> {
        let (server, model) = self.custom_server()?;
        crate::hosted_models::custom_context_window(&server, model, self.custom_api_key.as_deref()).or(self.custom_context_tokens)
    }

    /// The model the user's own server runs, empty when it isn't preferred or set up.
    pub(crate) fn custom_server_model(&self) -> &str {
        self.custom_server().map(|(_, model)| model).unwrap_or_default()
    }

    /// [`streamed_may_receive_google_data`], and for the user's own server the rule for its
    /// address and model. Looks a server's name up (blocking).
    pub fn streamed_may_receive_google_data(&self, provider: llm::Provider, call: Option<&LimitedUseSettings>) -> bool {
        if !matches!(provider, llm::Provider::Custom | llm::Provider::CustomLocal) {
            return streamed_may_receive_google_data(provider, call);
        }
        let policy = call.map_or_else(|| self.google_data_policy(), |c| c.policy);
        self.custom_server().is_some_and(|(server, model)| {
            llm::limited_use::provider_may_receive_google_data(provider, model, Some(server.base_url()), policy)
        })
    }

    /// The user's Limited Use switches (see [`set_limited_use_settings`]), for
    /// `llm::limited_use`. Both off until a shell turns them on.
    pub fn google_data_policy(&self) -> llm::limited_use::GoogleDataPolicy {
        limited_use_settings().policy
    }

    /// [`streamed_may_receive_google_data`] with no settings of this call: the
    /// process-wide ones decide (Windows, through [`set_limited_use_settings`]).
    pub fn streamed_provider_may_receive_google_data(&self, provider: llm::Provider) -> bool {
        self.streamed_may_receive_google_data(provider, None)
    }

    pub fn spend_cap_config(&self) -> llm::SpendCapConfig {
        llm::SpendCapConfig {
            user_daily_cents: self.user_daily_cap_cents,
            global_daily_cents: self.global_daily_cap_cents,
        }
    }
}

/// The routing JSON's `calendar` object: `{"connected", "from_unix_ms", "until_unix_ms", "connect_hint",
/// "events": [{"id", "title", "start_unix_ms", "end_unix_ms", "all_day", "attendees", "location", "link",
/// "source"}]}`. A wrong-typed top-level field degrades to its default (so `connected` is false and the
/// question gets the short "connect a calendar" answer); an event that does not parse is skipped.
fn parse_calendar(v: &serde_json::Value) -> Option<llm::calendar_ask::CalendarSnapshot> {
    let o = v.as_object()?;
    let ms = |k: &str| o.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
    Some(llm::calendar_ask::CalendarSnapshot {
        connected: o.get("connected").and_then(|x| x.as_bool()).unwrap_or(false),
        from_unix_ms: ms("from_unix_ms"),
        until_unix_ms: ms("until_unix_ms"),
        events: o
            .get("events")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|e| serde_json::from_value(e.clone()).ok()).collect())
            .unwrap_or_default(),
        connect_hint: o.get("connect_hint").and_then(|x| x.as_str()).unwrap_or_default().to_string(),
        meetings_only: o.get("meetings_only").and_then(|x| x.as_bool()).unwrap_or(false),
    })
}

/// Google "Limited Use" settings (`llm::limited_use`). Not fields of [`RoutingConfig`]:
/// Windows builds that struct with an exhaustive literal, so a new field would break its
/// build. The Mac sends them in every routing JSON: the switches are kept process-wide
/// from it ([`RoutingConfig::from_json`]), and a streamed prepare reads that call's own
/// streamed Ollama model and host (`ask::prepare_ask_for`). Windows calls
/// [`set_limited_use_settings`]. Until either does, everything is off (the safe side).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LimitedUseSettings {
    /// JSON `google_ai_billing_confirmed` and `remote_ollama_google_data`, bools that are
    /// false when absent, null or not a bool.
    pub policy: llm::limited_use::GoogleDataPolicy,
    /// JSON `streamed_ollama_model`: the Ollama model the shell streams prepared prompts
    /// (Ask, meeting Ask, window Ask) against. `None` (absent or empty) means unknown,
    /// and a streamed Ollama prompt then holds no Google user data unless
    /// `remote_ollama_google_data` is on.
    pub streamed_ollama_model: Option<String>,
    /// JSON `streamed_ollama_base_url`: the Ollama host that stream goes to. `None` is
    /// core's default, `http://localhost:11434`.
    pub streamed_ollama_base_url: Option<String>,
}

impl LimitedUseSettings {
    /// The settings in one routing JSON object; a missing or wrong-typed key is off.
    pub fn from_routing_json(v: &serde_json::Value) -> Self {
        let flag = |key: &str| v.get(key).and_then(|x| x.as_bool()).unwrap_or(false);
        let text = |key: &str| {
            v.get(key)
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(String::from)
        };
        LimitedUseSettings {
            policy: llm::limited_use::GoogleDataPolicy {
                google_ai_billing_confirmed: flag("google_ai_billing_confirmed"),
                remote_ollama_google_data: flag("remote_ollama_google_data"),
            },
            streamed_ollama_model: text("streamed_ollama_model"),
            streamed_ollama_base_url: text("streamed_ollama_base_url"),
        }
    }

    /// The settings in one routing JSON string; malformed or `None` is all off.
    pub fn from_routing_json_str(raw: Option<&str>) -> Self {
        raw.and_then(|r| serde_json::from_str::<serde_json::Value>(r).ok())
            .map(|v| Self::from_routing_json(&v))
            .unwrap_or_default()
    }
}

/// Whether the one provider the shell streams a prepared prompt against may receive Gmail
/// and Google Calendar text. `call` is the settings sent with THIS call (the Mac's routing
/// JSON for it): its switches decide, and its Ollama model and host are what streams.
/// Without them (`None`, or no model in them) the process-wide settings stand in.
///
/// For Ollama, fails closed (unless `remote_ollama_google_data` is on) when the model is
/// unknown, or when this call's model and the process-wide one are both known and differ:
/// the process-wide value is shared by every call, so another call could have changed it
/// between prepare and stream. The user's own server is refused here, where its address isn't
/// known: ask [`RoutingConfig::streamed_may_receive_google_data`].
pub fn streamed_may_receive_google_data(provider: llm::Provider, call: Option<&LimitedUseSettings>) -> bool {
    let global = limited_use_settings();
    let policy = call.map_or(global.policy, |c| c.policy);
    if provider != llm::Provider::Ollama {
        return llm::limited_use::provider_may_receive_google_data(provider, "", None, policy);
    }
    if policy.remote_ollama_google_data {
        return true;
    }
    let call_model = call.and_then(|c| c.streamed_ollama_model.as_deref());
    let model = match (call_model, global.streamed_ollama_model.as_deref()) {
        (Some(mine), Some(shared)) if mine != shared => return false,
        (Some(mine), _) => mine,
        (None, Some(shared)) => shared,
        (None, None) => return false,
    };
    let host = call
        .and_then(|c| c.streamed_ollama_base_url.as_deref())
        .or(global.streamed_ollama_base_url.as_deref());
    llm::limited_use::provider_may_receive_google_data(provider, model, host, policy)
}

#[cfg(not(test))]
static LIMITED_USE: std::sync::Mutex<Option<LimitedUseSettings>> = std::sync::Mutex::new(None);

// This crate's own tests run in parallel threads and set these, so each test thread
// keeps its own copy.
#[cfg(test)]
thread_local! {
    static LIMITED_USE: std::cell::RefCell<Option<LimitedUseSettings>> = const { std::cell::RefCell::new(None) };
}

/// Replaces the process-wide Limited Use settings (see [`LimitedUseSettings`]).
pub fn set_limited_use_settings(settings: LimitedUseSettings) {
    #[cfg(not(test))]
    {
        *LIMITED_USE.lock().unwrap_or_else(|e| e.into_inner()) = Some(settings);
    }
    #[cfg(test)]
    LIMITED_USE.with(|s| *s.borrow_mut() = Some(settings));
}

/// The current Limited Use settings; all off before any are set.
pub fn limited_use_settings() -> LimitedUseSettings {
    #[cfg(not(test))]
    {
        LIMITED_USE.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
    }
    #[cfg(test)]
    LIMITED_USE.with(|s| s.borrow().clone().unwrap_or_default())
}

// This crate's tests only: a transport that makes the client of every chain link routing builds,
// so a test drives a public entry point (`ask::answer_detailed`) with recording clients. The
// links, their order, the budgets and the exclusion gate are still routing's. Per test thread.
#[cfg(test)]
thread_local! {
    static TEST_TRANSPORT: std::cell::RefCell<Option<std::rc::Rc<Transport>>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` with every chain link's client on this thread made by `transport` (tests only).
#[cfg(test)]
pub(crate) fn with_test_transport<R>(transport: impl Fn(llm::Provider, &str) -> Box<dyn llm::LlmClient> + 'static, f: impl FnOnce() -> R) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_TRANSPORT.with(|t| *t.borrow_mut() = None);
        }
    }
    TEST_TRANSPORT.with(|t| *t.borrow_mut() = Some(std::rc::Rc::new(transport)));
    let _reset = Reset;
    f()
}

/// The client a chain link talks through: `client`, or in this crate's tests the one the test's
/// transport makes ([`with_test_transport`]). Outside tests it is `client`, unchanged.
fn link_client(provider: llm::Provider, model: &str, client: Box<dyn llm::LlmClient>) -> Box<dyn llm::LlmClient> {
    #[cfg(test)]
    if let Some(transport) = TEST_TRANSPORT.with(|t| t.borrow().clone()) {
        return transport(provider, model);
    }
    let _ = (provider, model);
    client
}

/// Assembles today's provider chain from `routing`. `ollama_model` is always used for
/// Ollama's own link — Ollama has no separate "preferred model" concept, since there's
/// only one Ollama model configured in Settings at a time. When
/// `routing.preferred_provider` names a hosted provider, that provider's link uses
/// `routing.preferred_model` (the user's actual pick); each *other* hosted provider, if
/// it also has a key configured, still gets a fallback link using its hardcoded default
/// model (a safety-net substitution doesn't need to match a model the user never
/// selected for it). `routing.sensitive` (FR-CHAT-5's local-only mode) short-circuits
/// to Ollama-only regardless of `preferred_provider` or which keys are configured. The
/// preferred provider becomes link 0 only if it's actually buildable (Ollama is always
/// buildable; a hosted provider needs its key present) — an unbuildable preference
/// (e.g. Anthropic picked but no Anthropic key saved) falls through to the default
/// Ollama-first order instead of silently dropping a link. Every hosted link is behind
/// `gate` (`crate::exclusion::current_gate`); the local links never are.
pub fn build_chain(ollama_model: &str, routing: &RoutingConfig, gate: &Arc<dyn HostedGate>) -> Vec<llm::ChainLink> {
    let ollama_link = || ollama_link(ollama_model, gate);
    if routing.sensitive {
        // Local-only mode: an Ollama cloud model is not local, so it is no link here.
        let mut chain: Vec<llm::ChainLink> = on_device_custom_link(routing).into_iter().chain(on_device_ollama_link(ollama_model)).collect();
        push_local_link(&mut chain);
        return chain;
    }

    // The preferred provider runs the user's model, or the current default when the stored
    // one was never chosen (empty, or an old default a routing save stored); every other
    // keyed provider runs its current default (`crate::model_defaults`).
    let defaults = crate::model_defaults::cached();
    let model_for = |provider: llm::Provider| {
        if routing.preferred_provider == provider.as_str() {
            crate::model_defaults::resolve(provider, Some(&routing.preferred_model), &defaults)
        } else {
            defaults.model(provider).to_string()
        }
    };
    let anthropic_model = model_for(llm::Provider::Anthropic);
    let openai_model = model_for(llm::Provider::OpenAI);
    let google_model = model_for(llm::Provider::Google);

    // OpenRouter has no hardcoded fallback model (their catalogue changes weekly), so
    // its link exists only once the user has picked one; preferred or not, it is that
    // model.
    let openrouter_model = if routing.preferred_provider == "openrouter" && !routing.preferred_model.is_empty() {
        routing.preferred_model.as_str()
    } else {
        routing.openrouter_model.as_str()
    };

    let mut ollama_slot = routing.use_local_model.then(ollama_link);
    let mut anthropic_slot = hosted_link(routing, llm::Provider::Anthropic, &anthropic_model, gate);
    let mut openai_slot = hosted_link(routing, llm::Provider::OpenAI, &openai_model, gate);
    let mut google_slot = hosted_link(routing, llm::Provider::Google, &google_model, gate);
    let mut openrouter_slot = hosted_link(routing, llm::Provider::OpenRouter, openrouter_model, gate);

    // Whimbrel AI is a link only when the user picked it: it spends their prepaid credit,
    // so it is never a silent fallback for another provider's failure. Its model is the
    // user's pick, or Whimbrel's default before one is made.
    let mut whimbrel_slot = if routing.preferred_provider == "whimbrel" {
        let model = if routing.preferred_model.is_empty() { FALLBACK_WHIMBREL_MODEL } else { routing.preferred_model.as_str() };
        hosted_link(routing, llm::Provider::Whimbrel, model, gate)
    } else {
        None
    };

    let mut chain = Vec::with_capacity(6);
    match routing.preferred_provider.as_str() {
        // First, or not at all (see `RoutingConfig::custom_base_url`).
        "custom" => chain.extend(custom_link(routing, gate)),
        "whimbrel" => {
            if let Some(link) = whimbrel_slot.take() {
                chain.push(link);
            }
        }
        "anthropic" => {
            if let Some(link) = anthropic_slot.take() {
                chain.push(link);
            }
        }
        "openai" => {
            if let Some(link) = openai_slot.take() {
                chain.push(link);
            }
        }
        "google" => {
            if let Some(link) = google_slot.take() {
                chain.push(link);
            }
        }
        "openrouter" => {
            if let Some(link) = openrouter_slot.take() {
                chain.push(link);
            }
        }
        _ => {
            if let Some(link) = ollama_slot.take() {
                chain.push(link);
            }
        }
    }
    if let Some(link) = ollama_slot.take() {
        chain.push(link);
    }
    if let Some(link) = anthropic_slot.take() {
        chain.push(link);
    }
    if let Some(link) = openai_slot.take() {
        chain.push(link);
    }
    if let Some(link) = google_slot.take() {
        chain.push(link);
    }
    if let Some(link) = openrouter_slot.take() {
        chain.push(link);
    }
    push_local_link(&mut chain);
    chain
}

/// Makes the client one chain link talks through, from the link's provider and model. A caller
/// that substitutes it (the cloud runner's tests) changes only that client: the chain's links,
/// their order, the budgets and the exclusion gate still come from routing ([`with_transport`]).
pub type Transport = dyn Fn(llm::Provider, &str) -> Box<dyn llm::LlmClient>;

/// `chain` with each link's client made by `transport`. A link that leaves this computer
/// ([`llm::is_hosted`]) is put behind `store`'s exclusion gate again, as routing puts it.
pub fn with_transport(store: &memory::Store, chain: Vec<llm::ChainLink>, transport: &Transport) -> Vec<llm::ChainLink> {
    let gate = crate::exclusion::current_gate(store);
    chain
        .into_iter()
        .map(|link| {
            let hosted = llm::is_hosted(link.provider, &link.model);
            let substituted = llm::ChainLink { client: transport(link.provider, &link.model), provider: link.provider, model: link.model };
            if hosted {
                llm::guard_hosted(substituted, gate.clone())
            } else {
                substituted
            }
        })
        .collect()
}

/// Whimbrel AI's own models, apart from the Anthropic key's: the server prices the newer
/// ids (server/src/aiProxy.ts `AI_PRICES`), and the Mac picks Sonnet 5.5 by default.
const CHEAP_WHIMBREL_MODEL: &str = "claude-haiku-5-5";
const FALLBACK_WHIMBREL_MODEL: &str = "claude-sonnet-5-5";

/// The hosted providers `build_chain` knows, in its default fallback order. Whimbrel AI is
/// not here: it joins a chain only as the preferred provider.
const HOSTED_PROVIDERS: [llm::Provider; 4] =
    [llm::Provider::Anthropic, llm::Provider::OpenAI, llm::Provider::Google, llm::Provider::OpenRouter];

/// The light-tier model for `provider`: the hosted providers' current default
/// (`crate::model_defaults`; each is its provider's cheap family), Whimbrel AI's own cheap
/// model. OpenRouter has none: its light model is the user's pick
/// (`RoutingConfig::openrouter_model`), so this answers `""` for it, as for the local ones.
/// No live-list check: a provider's list can omit an alias it answers to, so a model that
/// is gone shows up as a not-found answer instead (the link's one retry).
pub fn cheap_model_for(provider: llm::Provider) -> String {
    match provider {
        llm::Provider::Whimbrel => CHEAP_WHIMBREL_MODEL.to_string(),
        llm::Provider::Ollama
        | llm::Provider::OpenRouter
        | llm::Provider::Local
        | llm::Provider::Custom
        | llm::Provider::CustomLocal => String::new(),
        p => crate::model_defaults::cached().model(p).to_string(),
    }
}

/// The model `provider`'s light link runs: the cheap model, or for OpenRouter the user's
/// pick. Empty means no light link for that provider.
fn light_model(routing: &RoutingConfig, provider: llm::Provider) -> String {
    match provider {
        llm::Provider::OpenRouter => routing.openrouter_model.clone(),
        p => cheap_model_for(p),
    }
}

/// The Ollama link. An Ollama cloud model runs on Ollama's servers, so its link is hosted and
/// behind `gate` like any other ([`llm::is_ollama_cloud_model`]).
fn ollama_link(ollama_model: &str, gate: &Arc<dyn HostedGate>) -> llm::ChainLink {
    let link = llm::ChainLink {
        provider: llm::Provider::Ollama,
        model: ollama_model.to_string(),
        client: link_client(llm::Provider::Ollama, ollama_model, Box::new(llm::OllamaClient::new(ollama_model))),
    };
    if llm::is_ollama_cloud_model(ollama_model) {
        llm::guard_hosted(link, gate.clone())
    } else {
        link
    }
}

/// The Ollama link when its model runs on this computer; `None` for an Ollama cloud model.
fn on_device_ollama_link(ollama_model: &str) -> Option<llm::ChainLink> {
    (!llm::is_ollama_cloud_model(ollama_model)).then(|| llm::ChainLink {
        provider: llm::Provider::Ollama,
        model: ollama_model.to_string(),
        client: link_client(llm::Provider::Ollama, ollama_model, Box::new(llm::OllamaClient::new(ollama_model))),
    })
}

/// The link to the user's own server, when it is preferred and set up. A server that doesn't
/// count as local ([`llm::CustomServer::provider_for`]) is hosted and behind `gate`.
fn custom_link(routing: &RoutingConfig, gate: &Arc<dyn HostedGate>) -> Option<llm::ChainLink> {
    let (server, model) = routing.custom_server()?;
    let provider = server.provider_for(model);
    let client = Box::new(llm::OpenAIClient::custom(server, routing.custom_api_key.clone(), model));
    let link = llm::ChainLink { provider, model: model.to_string(), client: link_client(provider, model, client) };
    Some(if llm::is_hosted(provider, model) { llm::guard_hosted(link, gate.clone()) } else { link })
}

/// [`custom_link`] when the server counts as local; `None` otherwise.
fn on_device_custom_link(routing: &RoutingConfig) -> Option<llm::ChainLink> {
    let on_device = routing.custom_provider() == Some(llm::Provider::CustomLocal);
    // Never used: an on-device link has no gate.
    let gate: Arc<dyn HostedGate> = Arc::new(llm::guard::RefuseAllHosted);
    on_device.then(|| custom_link(routing, &gate)).flatten()
}

/// The bundled model, once it's installed. Always last: anything the user set up comes first.
fn push_local_link(chain: &mut Vec<llm::ChainLink>) {
    let installed = crate::local_model::is_configured();
    #[cfg(test)]
    let installed = installed || TEST_LOCAL_INSTALLED.with(|f| f.get());
    push_local_link_if(installed, chain)
}

// This crate's tests only: the bundled model reads as installed on this thread, without
// `local_model::configure`, which every test in the process would see.
#[cfg(test)]
thread_local! {
    static TEST_LOCAL_INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn push_local_link_if(installed: bool, chain: &mut Vec<llm::ChainLink>) {
    if installed {
        chain.push(llm::ChainLink {
            provider: llm::Provider::Local,
            model: crate::local_model::MODEL_ID.to_string(),
            client: Box::new(crate::local_model::LocalClient),
        });
    }
}

/// A hosted link at `model`, or `None` when the user holds no key for `provider` or
/// `model` is empty (OpenRouter before a pick). A link on the user's own Anthropic,
/// OpenAI or Google key retries once with the provider's current default when the
/// provider says `model` doesn't exist ([`crate::model_defaults::fallback_for`]). The one
/// place a chain's hosted client is made, and it is always behind `gate`.
fn hosted_link(
    routing: &RoutingConfig,
    provider: llm::Provider,
    model: &str,
    gate: &Arc<dyn HostedGate>,
) -> Option<llm::ChainLink> {
    if model.is_empty() {
        return None;
    }
    let fallback = || crate::model_defaults::fallback_for(provider, model, &crate::model_defaults::cached());
    let client: Box<dyn llm::LlmClient> = match provider {
        llm::Provider::Anthropic => {
            Box::new(llm::AnthropicClient::new(routing.anthropic_key.clone()?, model).with_fallback_model(fallback()))
        }
        llm::Provider::OpenAI => Box::new(llm::OpenAIClient::new(routing.openai_key.clone()?, model).with_fallback_model(fallback())),
        llm::Provider::Google => Box::new(llm::GoogleClient::new(routing.google_key.clone()?, model).with_fallback_model(fallback())),
        llm::Provider::OpenRouter => Box::new(llm::OpenAIClient::openrouter(routing.openrouter_key.clone()?, model)),
        llm::Provider::Whimbrel => Box::new(llm::AnthropicClient::whimbrel(
            routing.whimbrel_id_token.clone()?,
            routing.whimbrel_device_key.clone()?,
            model,
        )),
        // Not made from a key and a model alone: see `ollama_link`, `custom_link`.
        llm::Provider::Ollama | llm::Provider::Local | llm::Provider::Custom | llm::Provider::CustomLocal => return None,
    };
    let client = link_client(provider, model, client);
    Some(llm::guard_hosted(llm::ChainLink { provider, model: model.to_string(), client }, gate.clone()))
}

/// The light chain: the user's own server first when it is preferred (a small task there costs
/// nothing, and asking Ollama instead could load a second large model on the same computer), the
/// local model (when enabled), then every hosted provider the user holds a key for at its cheap
/// model, cheapest first by `llm::price_rank`.
fn build_light_chain(ollama_model: &str, routing: &RoutingConfig, gate: &Arc<dyn HostedGate>) -> Vec<llm::ChainLink> {
    let whimbrel = (routing.preferred_provider == "whimbrel").then_some(llm::Provider::Whimbrel);
    let mut hosted: Vec<llm::ChainLink> = HOSTED_PROVIDERS
        .iter()
        .copied()
        .chain(whimbrel)
        .filter_map(|p| hosted_link(routing, p, &light_model(routing, p), gate))
        .collect();
    hosted.sort_by(|a, b| llm::price_rank(a.provider, &a.model).total_cmp(&llm::price_rank(b.provider, &b.model)));
    let mut chain = Vec::with_capacity(hosted.len() + 2);
    chain.extend(custom_link(routing, gate));
    if routing.use_local_model {
        chain.push(ollama_link(ollama_model, gate));
    }
    chain.extend(hosted);
    push_local_link(&mut chain);
    chain
}

/// The chain for one call of `task`: the light chain for light tasks when cheap-first
/// is on, otherwise [`build_chain`]. Sensitive mode is Ollama-only for every task.
pub fn build_chain_for(
    task: llm::TaskKind,
    ollama_model: &str,
    routing: &RoutingConfig,
    gate: &Arc<dyn HostedGate>,
) -> Vec<llm::ChainLink> {
    if routing.sensitive {
        return build_chain(ollama_model, routing, gate);
    }
    match task.tier() {
        llm::Tier::Light if routing.cheap_first => build_light_chain(ollama_model, routing, gate),
        _ => build_chain(ollama_model, routing, gate),
    }
}

/// On-device links only: the user's own server when it is preferred and is this computer, Ollama when enabled (and its model is not an Ollama cloud model), then
/// the bundled model when installed. Never a hosted link, whatever keys are set, so never behind
/// the exclusion gate: where a request that carries an excluded client goes.
pub fn build_local_chain(ollama_model: &str, routing: &RoutingConfig) -> Vec<llm::ChainLink> {
    let ollama = routing.use_local_model.then(|| on_device_ollama_link(ollama_model)).flatten();
    let mut chain: Vec<llm::ChainLink> = on_device_custom_link(routing).into_iter().chain(ollama).collect();
    push_local_link(&mut chain);
    chain
}

/// How one routine picks its model: today's chain, the light chain, or one provider and
/// model pinned first. Stored on the `routine` row as `default`, `cheapest`, or
/// `<provider>/<model>`; a value in any other shape is rejected at write time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutineModelPref {
    Default,
    Cheapest,
    Pinned { provider: llm::Provider, model: String },
}

impl RoutineModelPref {
    /// A malformed stored value reads as `Default`, so an old row or a hand edit can
    /// never stop a routine from running.
    pub fn parse(raw: &str) -> Self {
        Self::try_parse(raw).unwrap_or(Self::Default)
    }

    /// `None` for any value outside the three shapes.
    pub fn try_parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        match raw {
            "default" => return Some(Self::Default),
            "cheapest" => return Some(Self::Cheapest),
            _ => {}
        }
        // OpenRouter model ids carry their own slash (`vendor/model`), so split on the
        // first one only.
        let (provider, model) = raw.split_once('/')?;
        let provider = llm::Provider::parse(provider)?;
        if model.is_empty() {
            return None;
        }
        Some(Self::Pinned { provider, model: model.to_string() })
    }

    pub fn as_string(&self) -> String {
        match self {
            Self::Default => "default".to_string(),
            Self::Cheapest => "cheapest".to_string(),
            Self::Pinned { provider, model } => format!("{}/{}", provider.as_str(), model),
        }
    }
}

/// The chain for one routine run. `Pinned` puts that provider at that model first when
/// its key exists (a pinned Ollama uses the pinned model instead of `ollama_model`) and
/// the standard chain after it, minus the duplicate; a pinned provider with no key falls
/// through to the standard chain, the way an unbuildable preferred provider does.
pub fn build_chain_for_routine(
    pref: &RoutineModelPref,
    ollama_model: &str,
    routing: &RoutingConfig,
    gate: &Arc<dyn HostedGate>,
) -> Vec<llm::ChainLink> {
    // Local-only mode: the same on-device links every other task gets, whatever the routine prefers.
    let pref = if routing.sensitive { &RoutineModelPref::Default } else { pref };
    match pref {
        RoutineModelPref::Default => build_chain(ollama_model, routing, gate),
        RoutineModelPref::Cheapest if routing.cheap_first => build_light_chain(ollama_model, routing, gate),
        RoutineModelPref::Cheapest => build_chain(ollama_model, routing, gate),
        RoutineModelPref::Pinned { provider, model } => {
            let pinned = match provider {
                llm::Provider::Ollama => Some(ollama_link(model, gate)),
                p => hosted_link(routing, *p, model, gate),
            };
            let Some(pinned) = pinned else {
                return build_chain(ollama_model, routing, gate);
            };
            let mut chain = vec![pinned];
            chain.extend(build_chain(ollama_model, routing, gate).into_iter().filter(|l| l.provider != *provider));
            chain
        }
    }
}

#[cfg(test)]
mod local_link_tests {
    use super::*;

    #[test]
    fn the_local_model_goes_last_and_only_once_installed() {
        let mut chain = vec![ollama_link("m", &(Arc::new(llm::NoExclusions) as Arc<dyn HostedGate>))];
        push_local_link_if(false, &mut chain);
        assert_eq!(chain.len(), 1);
        push_local_link_if(true, &mut chain);
        assert_eq!(chain.iter().map(|l| l.provider).collect::<Vec<_>>(), [llm::Provider::Ollama, llm::Provider::Local]);
    }

    #[test]
    fn the_local_model_is_on_device() {
        assert!(llm::Provider::Local.is_local());
        assert_eq!(llm::Provider::parse("local"), Some(llm::Provider::Local));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm::{Provider, TaskKind};

    /// No client excluded: the gate the chain tests run under.
    fn open() -> Arc<dyn HostedGate> {
        Arc::new(llm::guard::NoExclusions)
    }

    fn providers(chain: &[llm::ChainLink]) -> Vec<llm::Provider> {
        chain.iter().map(|l| l.provider).collect()
    }

    fn all_keys() -> RoutingConfig {
        RoutingConfig {
            anthropic_key: Some("a".into()),
            openai_key: Some("o".into()),
            google_key: Some("g".into()),
            ..RoutingConfig::default()
        }
    }

    fn with_whimbrel() -> RoutingConfig {
        RoutingConfig {
            whimbrel_id_token: Some("id-token".into()),
            whimbrel_device_key: Some("device-key".into()),
            ..all_keys()
        }
    }

    #[test]
    fn debug_output_redacts_the_whimbrel_token_and_every_key() {
        let cfg = RoutingConfig {
            anthropic_key: Some("sk-ant-secret-anthropic".into()),
            openai_key: Some("sk-secret-openai".into()),
            google_key: Some("secret-google".into()),
            typesafe_key: Some("secret-typesafe".into()),
            openrouter_key: Some("sk-or-secret-openrouter".into()),
            whimbrel_id_token: Some("eyJ-secret-id-token".into()),
            whimbrel_device_key: Some("secret-device-key".into()),
            custom_base_url: "http://me:secret-in-address@10.0.0.5".into(),
            custom_api_key: Some("secret-custom".into()),
            preferred_provider: "whimbrel".into(),
            ..RoutingConfig::default()
        };
        let out = format!("{cfg:?}");
        for secret in [
            "sk-ant-secret-anthropic",
            "sk-secret-openai",
            "secret-google",
            "secret-typesafe",
            "sk-or-secret-openrouter",
            "eyJ-secret-id-token",
            "secret-device-key",
            "secret-in-address",
            "secret-custom",
        ] {
            assert!(!out.contains(secret), "Debug leaked {secret}: {out}");
        }
        assert!(out.contains("whimbrel_id_token: Some(\"<redacted>\")"), "{out}");
        assert!(out.contains("preferred_provider: \"whimbrel\""), "{out}");
        let alt = format!("{cfg:#?}");
        assert!(!alt.contains("eyJ-secret-id-token"), "{alt}");
        // An absent key still reads as None, so the output stays useful.
        assert!(format!("{:?}", RoutingConfig::default()).contains("whimbrel_id_token: None"));
    }

    #[test]
    fn whimbrel_is_never_in_the_default_chain() {
        let routing = RoutingConfig { preferred_provider: "anthropic".into(), preferred_model: "claude-opus-5".into(), ..with_whimbrel() };
        for task in [TaskKind::Chat, TaskKind::ConversationTitle] {
            let chain = build_chain_for(task, "gemma4:12b", &routing, &open());
            assert!(!providers(&chain).contains(&Provider::Whimbrel), "{task:?}");
        }
        assert!(!providers(&build_chain("gemma4:12b", &with_whimbrel(), &open())).contains(&Provider::Whimbrel));
    }

    #[test]
    fn preferred_whimbrel_comes_first_then_others() {
        let routing = RoutingConfig { preferred_provider: "whimbrel".into(), preferred_model: "claude-sonnet-5".into(), ..with_whimbrel() };
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(
            providers(&chain),
            vec![Provider::Whimbrel, Provider::Ollama, Provider::Anthropic, Provider::OpenAI, Provider::Google]
        );
        assert_eq!(chain[0].model, "claude-sonnet-5");
        assert_eq!(chain[2].model, "claude-haiku-5-5", "Anthropic is only a fallback here, at its default");
        // A Whimbrel-only user still gets light tasks done, at the cheap model.
        let light = build_chain_for(TaskKind::ConversationTitle, "gemma4:12b", &routing, &open());
        assert!(providers(&light).contains(&Provider::Whimbrel));
    }

    #[test]
    fn whimbrel_without_token_is_skipped() {
        for routing in [
            RoutingConfig { preferred_provider: "whimbrel".into(), ..all_keys() },
            RoutingConfig { preferred_provider: "whimbrel".into(), whimbrel_id_token: Some("t".into()), ..all_keys() },
            RoutingConfig { preferred_provider: "whimbrel".into(), whimbrel_device_key: Some("d".into()), ..all_keys() },
        ] {
            let chain = build_chain("gemma4:12b", &routing, &open());
            assert_eq!(providers(&chain), vec![Provider::Ollama, Provider::Anthropic, Provider::OpenAI, Provider::Google]);
            assert!(!providers(&build_chain_for(TaskKind::TopicName, "gemma4:12b", &routing, &open())).contains(&Provider::Whimbrel));
        }
    }

    #[test]
    fn from_json_reads_the_whimbrel_credentials() {
        let r = RoutingConfig::from_json(Some(r#"{"whimbrel_id_token":"t","whimbrel_device_key":"d","preferred_provider":"whimbrel"}"#));
        assert_eq!((r.whimbrel_id_token.as_deref(), r.whimbrel_device_key.as_deref()), (Some("t"), Some("d")));
        let r = RoutingConfig::from_json(Some(r#"{"whimbrel_id_token":7}"#));
        assert_eq!((r.whimbrel_id_token, r.whimbrel_device_key), (None, None));
        let r = RoutingConfig::from_json(Some("{}"));
        assert_eq!((r.whimbrel_id_token, r.whimbrel_device_key), (None, None));
    }

    #[test]
    fn the_limited_use_settings_default_off_and_degrade_to_off() {
        for raw in [
            "{}",
            r#"{"google_ai_billing_confirmed":"yes","remote_ollama_google_data":1,"streamed_ollama_model":""}"#,
            r#"{"google_ai_billing_confirmed":null,"streamed_ollama_model":7}"#,
        ] {
            RoutingConfig::from_json(Some(raw));
            assert_eq!(limited_use_settings(), LimitedUseSettings::default(), "{raw}");
            assert_eq!(LimitedUseSettings::from_routing_json_str(Some(raw)), LimitedUseSettings::default(), "{raw}");
        }
        assert_eq!(LimitedUseSettings::from_routing_json_str(None), LimitedUseSettings::default());
        assert_eq!(LimitedUseSettings::from_routing_json_str(Some("not json")), LimitedUseSettings::default());
        let raw = r#"{"google_ai_billing_confirmed":true,"remote_ollama_google_data":true,"streamed_ollama_model":" gemma4:12b ","streamed_ollama_base_url":"http://127.0.0.1:11434"}"#;
        let r = RoutingConfig::from_json(Some(raw));
        let on = llm::limited_use::GoogleDataPolicy { google_ai_billing_confirmed: true, remote_ollama_google_data: true };
        assert_eq!(r.google_data_policy(), on);
        assert_eq!(limited_use_settings().streamed_ollama_model, None, "the streamed model is per call, never kept");
        let call = LimitedUseSettings::from_routing_json_str(Some(raw));
        assert_eq!(call.policy, on);
        assert_eq!(call.streamed_ollama_model.as_deref(), Some("gemma4:12b"));
        assert_eq!(call.streamed_ollama_base_url.as_deref(), Some("http://127.0.0.1:11434"));
        // A later JSON without them turns the switches off again.
        RoutingConfig::from_json(Some("{}"));
        assert_eq!(limited_use_settings(), LimitedUseSettings::default());
    }

    fn settings(model: Option<&str>, remote: bool) -> LimitedUseSettings {
        LimitedUseSettings {
            policy: llm::limited_use::GoogleDataPolicy { remote_ollama_google_data: remote, ..Default::default() },
            streamed_ollama_model: model.map(String::from),
            streamed_ollama_base_url: None,
        }
    }

    /// A streamed Ollama prompt is checked against the model the shell actually streams,
    /// never `preferred_model`; unknown fails closed.
    #[test]
    fn a_streamed_ollama_prompt_needs_its_real_model_and_fails_closed() {
        let r = RoutingConfig { preferred_provider: "ollama".into(), preferred_model: "gemma4:12b".into(), ..RoutingConfig::default() };
        set_limited_use_settings(settings(None, false));
        assert!(!r.streamed_provider_may_receive_google_data(llm::Provider::Ollama), "unknown model: closed");
        set_limited_use_settings(settings(Some("gpt-oss:120b-cloud"), false));
        assert!(!r.streamed_provider_may_receive_google_data(llm::Provider::Ollama), "preferred_model is not what streams");
        set_limited_use_settings(settings(Some("gemma4:12b"), false));
        assert!(r.streamed_provider_may_receive_google_data(llm::Provider::Ollama));
        set_limited_use_settings(settings(None, true));
        assert!(r.streamed_provider_may_receive_google_data(llm::Provider::Ollama));
        set_limited_use_settings(LimitedUseSettings::default());
        assert!(r.streamed_provider_may_receive_google_data(llm::Provider::Anthropic));
        assert!(!r.streamed_provider_may_receive_google_data(llm::Provider::Google));
        assert!(!r.streamed_provider_may_receive_google_data(llm::Provider::OpenRouter));
    }

    /// This call's model decides; the shared value only stands in when the call names
    /// none, and a disagreement between the two fails closed. A remote host is checked too.
    #[test]
    fn a_calls_own_streamed_model_decides_and_a_disagreement_fails_closed() {
        let ollama = llm::Provider::Ollama;
        set_limited_use_settings(LimitedUseSettings::default());
        assert!(!streamed_may_receive_google_data(ollama, Some(&settings(Some("gpt-oss:120b-cloud"), false))));
        assert!(streamed_may_receive_google_data(ollama, Some(&settings(Some("gemma4:12b"), false))));
        assert!(!streamed_may_receive_google_data(ollama, Some(&settings(None, false))), "no model anywhere");
        assert!(streamed_may_receive_google_data(ollama, Some(&settings(Some("gpt-oss:120b-cloud"), true))), "the switch allows it");

        // Windows set a local model process-wide: a call naming a cloud one is closed,
        // and so is a call naming a different local model (they disagree).
        set_limited_use_settings(settings(Some("gemma4:12b"), false));
        assert!(!streamed_may_receive_google_data(ollama, Some(&settings(Some("gpt-oss:120b-cloud"), false))));
        assert!(!streamed_may_receive_google_data(ollama, Some(&settings(Some("llama3:8b"), false))));
        assert!(streamed_may_receive_google_data(ollama, Some(&settings(Some("gemma4:12b"), false))));
        assert!(streamed_may_receive_google_data(ollama, Some(&settings(None, false))), "the shared value stands in");

        // A shared cloud model never turns a call's local one into a pass, nor the reverse.
        set_limited_use_settings(settings(Some("gpt-oss:120b-cloud"), false));
        assert!(!streamed_may_receive_google_data(ollama, Some(&settings(Some("gemma4:12b"), false))));
        assert!(!streamed_may_receive_google_data(ollama, None));

        // The call's host: Ollama at a public address is closed without the switch, one on the
        // user's network or Tailscale isn't.
        set_limited_use_settings(LimitedUseSettings::default());
        let at = |url: &str| LimitedUseSettings { streamed_ollama_base_url: Some(url.into()), ..settings(Some("gemma4:12b"), false) };
        assert!(!streamed_may_receive_google_data(ollama, Some(&at("https://8.8.8.8"))));
        assert!(streamed_may_receive_google_data(ollama, Some(&at("http://192.168.1.9:11434"))));
        assert!(streamed_may_receive_google_data(ollama, Some(&at("http://100.100.1.2:11434"))));
    }

    /// The user's own server at `address`, preferred, with every hosted key set too.
    fn custom_at(address: &str) -> RoutingConfig {
        RoutingConfig { preferred_provider: "custom".into(), custom_base_url: address.into(), custom_model: "my-model".into(), ..all_keys() }
    }

    const HERE: &str = "http://localhost:8080/v1";
    const LAN: &str = "http://192.168.1.9:8080";
    const PUBLIC: &str = "https://8.8.8.8";

    #[test]
    fn from_json_reads_the_custom_server() {
        let r = RoutingConfig::from_json(Some(
            r#"{"preferred_provider":"custom","custom_base_url":" http://localhost:8080 ","custom_model":" m ","custom_api_key":" k "}"#,
        ));
        assert_eq!((r.custom_base_url.as_str(), r.custom_model.as_str(), r.custom_api_key.as_deref()), ("http://localhost:8080", "m", Some("k")));
        assert_eq!(r.custom_provider(), Some(Provider::CustomLocal));
        let r = RoutingConfig::from_json(Some(r#"{"custom_base_url":1,"custom_model":null,"custom_api_key":"  "}"#));
        assert_eq!((r.custom_base_url.as_str(), r.custom_model.as_str(), r.custom_api_key), ("", "", None));
    }

    #[test]
    fn from_json_reads_the_custom_servers_context_window() {
        let window = |json: &str| RoutingConfig::from_json(Some(json)).custom_context_tokens;
        assert_eq!(window(r#"{"custom_context_tokens":131072}"#), Some(131_072));
        for unset in [r#"{}"#, r#"{"custom_context_tokens":0}"#, r#"{"custom_context_tokens":-5}"#, r#"{"custom_context_tokens":""}"#, r#"{"custom_context_tokens":"131072"}"#, r#"{"custom_context_tokens":null}"#, r#"{"custom_context_tokens":1.5}"#] {
            assert_eq!(window(unset), None, "{unset}");
        }
        assert_eq!(RoutingConfig::default().custom_context_tokens, None);
        let cfg = RoutingConfig { custom_context_tokens: Some(32_768), ..RoutingConfig::default() };
        assert!(format!("{cfg:?}").contains("custom_context_tokens: Some(32768)"));
    }

    #[test]
    fn a_preferred_custom_server_goes_first_for_every_task() {
        for (address, provider) in [(HERE, Provider::CustomLocal), (LAN, Provider::CustomLocal), (PUBLIC, Provider::Custom)] {
            let routing = custom_at(address);
            let rest = [Provider::Ollama, Provider::Anthropic, Provider::OpenAI, Provider::Google];
            for task in [TaskKind::Chat, TaskKind::ConversationTitle] {
                let chain = build_chain_for(task, "gemma4:12b", &routing, &open());
                assert_eq!(chain[0].model, "my-model");
                assert_eq!(providers(&chain), [&[provider], &rest[..]].concat(), "{address} {task:?}");
            }
            for pref in [RoutineModelPref::Default, RoutineModelPref::Cheapest] {
                assert_eq!(build_chain_for_routine(&pref, "gemma4:12b", &routing, &open())[0].provider, provider);
            }
        }
        let picked = RoutingConfig { preferred_model: "picked".into(), ..custom_at(HERE) };
        assert_eq!(build_chain("gemma4:12b", &picked, &open())[0].model, "picked");
    }

    #[test]
    fn a_custom_server_is_no_link_unless_it_is_preferred_and_set_up() {
        for routing in [
            RoutingConfig { preferred_provider: "anthropic".into(), ..custom_at(HERE) },
            RoutingConfig { custom_model: String::new(), ..custom_at(HERE) },
            custom_at(""),
            custom_at("http://8.8.8.8"),
        ] {
            assert_eq!(routing.custom_provider(), None);
            for task in [TaskKind::Chat, TaskKind::ConversationTitle] {
                let chain = build_chain_for(task, "gemma4:12b", &routing, &open());
                assert!(chain.iter().all(|l| l.model != "my-model"), "{task:?}");
                assert_eq!(chain.len(), 4, "{task:?}: the rest still answer");
            }
        }
    }

    /// Local-only mode, and a request that carries an excluded client: this computer and the
    /// user's own network.
    #[test]
    fn only_a_custom_server_at_home_joins_a_local_chain() {
        let sensitive = |address: &str| RoutingConfig { sensitive: true, ..custom_at(address) };
        let on = [Provider::CustomLocal, Provider::Ollama];
        for (address, model, want) in [(HERE, "my-model", &on[..]), (LAN, "my-model", &on[..]), (LAN, "gpt-oss:120b-cloud", &on[1..]), (PUBLIC, "my-model", &on[1..]), (HERE, "gpt-oss:120b-cloud", &on[1..])] {
            let routing = RoutingConfig { custom_model: model.into(), ..sensitive(address) };
            assert_eq!(providers(&build_chain("gemma4:12b", &routing, &open())), want, "{address} {model}");
            assert_eq!(providers(&build_chain_for_routine(&RoutineModelPref::Default, "gemma4:12b", &routing, &open())), want);
            assert_eq!(providers(&build_local_chain("gemma4:12b", &routing)), want);
        }
        // "Use local model" is about Ollama.
        let routing = RoutingConfig { use_local_model: false, ..custom_at(HERE) };
        assert_eq!(providers(&build_local_chain("gemma4:12b", &routing)), [Provider::CustomLocal]);
    }

    #[test]
    fn a_streamed_custom_prompt_holds_google_data_by_where_the_server_is() {
        set_limited_use_settings(LimitedUseSettings::default());
        let allowed = |r: &RoutingConfig, call: Option<&LimitedUseSettings>| r.streamed_may_receive_google_data(r.custom_provider().unwrap(), call);
        for address in [HERE, LAN, "http://100.100.1.2:8080", "http://[fd7a:115c:a1e0::5]:8080"] {
            assert!(allowed(&custom_at(address), None), "{address}");
        }
        let cloud = RoutingConfig { custom_model: "gpt-oss:120b-cloud".into(), ..custom_at(HERE) };
        for routing in [custom_at(PUBLIC), cloud] {
            assert!(!allowed(&routing, None));
            assert!(allowed(&routing, Some(&settings(None, true))), "the switch allows it");
        }
        // Where only the provider is known, closed.
        assert!(!streamed_may_receive_google_data(Provider::Custom, None));
        assert!(!streamed_may_receive_google_data(Provider::CustomLocal, None));
    }

    #[test]
    fn from_json_reads_cheap_first_and_use_local_model_and_defaults_both_on() {
        let r = RoutingConfig::from_json(None);
        assert!(r.cheap_first && r.use_local_model);
        let r = RoutingConfig::from_json(Some(r#"{"cheap_first":false,"use_local_model":false}"#));
        assert!(!r.cheap_first && !r.use_local_model);
        let r = RoutingConfig::from_json(Some(r#"{"cheap_first":"no","use_local_model":0}"#));
        assert!(r.cheap_first && r.use_local_model, "a wrong-typed field degrades to its default");
    }

    #[test]
    fn light_chain_is_ollama_then_hosted_cheap_models_by_price() {
        let chain = build_chain_for(TaskKind::ConversationTitle, "gemma4:12b", &all_keys(), &open());
        assert_eq!(providers(&chain), vec![Provider::Ollama, Provider::Anthropic, Provider::OpenAI, Provider::Google]);
        assert_eq!(chain[1].model, "claude-haiku-5-5");
        assert_eq!(chain[2].model, "gpt-5.4-mini");
        assert_eq!(chain[3].model, "gemini-flash-latest");
    }

    #[test]
    fn light_chain_ignores_the_preferred_provider_and_skips_providers_without_a_key() {
        let routing = RoutingConfig {
            anthropic_key: Some("a".into()),
            preferred_provider: "anthropic".into(),
            preferred_model: "claude-opus-5".into(),
            ..RoutingConfig::default()
        };
        let chain = build_chain_for(TaskKind::TopicName, "gemma4:12b", &routing, &open());
        assert_eq!(providers(&chain), vec![Provider::Ollama, Provider::Anthropic]);
        assert_eq!(chain[1].model, "claude-haiku-5-5", "the cheap model, not the preferred one");
    }

    #[test]
    fn standard_tasks_and_cheap_first_off_use_the_standard_chain() {
        let routing = RoutingConfig { preferred_provider: "anthropic".into(), preferred_model: "claude-opus-5".into(), ..all_keys() };
        let standard = build_chain_for(TaskKind::Chat, "gemma4:12b", &routing, &open());
        assert_eq!(providers(&standard), vec![Provider::Anthropic, Provider::Ollama, Provider::OpenAI, Provider::Google]);
        assert_eq!(standard[0].model, "claude-opus-5");

        let routing = RoutingConfig { cheap_first: false, ..routing };
        let light_off = build_chain_for(TaskKind::ProfileSuggest, "gemma4:12b", &routing, &open());
        assert_eq!(providers(&light_off), providers(&standard));
        assert_eq!(light_off[0].model, "claude-opus-5");
    }

    #[test]
    fn sensitive_is_ollama_only_for_both_tiers_and_ignores_use_local_model() {
        let routing = RoutingConfig { sensitive: true, use_local_model: false, ..all_keys() };
        for task in [TaskKind::Chat, TaskKind::ConversationTitle] {
            assert_eq!(providers(&build_chain_for(task, "gemma4:12b", &routing, &open())), vec![Provider::Ollama]);
        }
        assert_eq!(
            providers(&build_chain_for_routine(&RoutineModelPref::Cheapest, "gemma4:12b", &routing, &open())),
            vec![Provider::Ollama]
        );
    }

    #[test]
    fn use_local_model_off_drops_ollama_from_standard_and_light_chains() {
        let routing = RoutingConfig { use_local_model: false, ..all_keys() };
        assert_eq!(
            providers(&build_chain("gemma4:12b", &routing, &open())),
            vec![Provider::Anthropic, Provider::OpenAI, Provider::Google]
        );
        assert_eq!(
            providers(&build_chain_for(TaskKind::ConversationTitle, "gemma4:12b", &routing, &open())),
            vec![Provider::Anthropic, Provider::OpenAI, Provider::Google]
        );
        // No keys and no local model: an empty chain, which try_chain reports as a
        // provider failure, the same as every other "nothing to call" case.
        let routing = RoutingConfig { use_local_model: false, ..RoutingConfig::default() };
        assert!(build_chain("gemma4:12b", &routing, &open()).is_empty());
    }

    #[test]
    fn the_cheap_model_is_the_providers_current_default() {
        assert_eq!(cheap_model_for(Provider::Google), "gemini-flash-latest");
        assert_eq!(cheap_model_for(Provider::Anthropic), "claude-haiku-5-5");
        assert_eq!(cheap_model_for(Provider::OpenAI), "gpt-5.4-mini");
        assert_eq!(cheap_model_for(Provider::Whimbrel), "claude-haiku-5-5");
        assert_eq!(cheap_model_for(Provider::Ollama), "");
        assert_eq!(cheap_model_for(Provider::OpenRouter), "");
    }

    #[test]
    fn a_stored_old_default_runs_the_current_default_and_a_choice_runs_as_chosen() {
        for (provider, stored, runs) in [
            ("google", "gemini-2.5-flash", "gemini-flash-latest"),
            ("google", "", "gemini-flash-latest"),
            ("anthropic", "claude-haiku-4-5", "claude-haiku-5-5"),
            ("openai", "gpt-4o-mini", "gpt-5.4-mini"),
            ("openai", "gpt-4.1", "gpt-4.1"),
        ] {
            let routing = RoutingConfig { preferred_provider: provider.into(), preferred_model: stored.into(), ..all_keys() };
            let chain = build_chain("gemma4:12b", &routing, &open());
            assert_eq!((chain[0].provider.as_str(), chain[0].model.as_str()), (provider, runs), "{stored}");
        }
    }

    #[test]
    fn routine_model_pref_parses_the_three_shapes_and_rejects_the_rest() {
        assert_eq!(RoutineModelPref::try_parse("default"), Some(RoutineModelPref::Default));
        assert_eq!(RoutineModelPref::try_parse(" cheapest "), Some(RoutineModelPref::Cheapest));
        assert_eq!(
            RoutineModelPref::try_parse("anthropic/claude-sonnet-5"),
            Some(RoutineModelPref::Pinned { provider: Provider::Anthropic, model: "claude-sonnet-5".into() })
        );
        assert_eq!(
            RoutineModelPref::try_parse("ollama/gemma4:12b"),
            Some(RoutineModelPref::Pinned { provider: Provider::Ollama, model: "gemma4:12b".into() })
        );
        for bad in ["", "cheap", "anthropic", "anthropic/", "venice/llama", "default/x"] {
            assert_eq!(RoutineModelPref::try_parse(bad), None, "{bad:?}");
            assert_eq!(RoutineModelPref::parse(bad), RoutineModelPref::Default, "{bad:?}");
        }
        for pref in [
            RoutineModelPref::Default,
            RoutineModelPref::Cheapest,
            RoutineModelPref::Pinned { provider: Provider::Google, model: "gemini-2.5-pro".into() },
        ] {
            assert_eq!(RoutineModelPref::try_parse(&pref.as_string()), Some(pref));
        }
    }

    #[test]
    fn routine_chain_follows_the_routine_preference() {
        let routing = all_keys();
        assert_eq!(
            providers(&build_chain_for_routine(&RoutineModelPref::Default, "gemma4:12b", &routing, &open())),
            providers(&build_chain("gemma4:12b", &routing, &open()))
        );
        let cheapest = build_chain_for_routine(&RoutineModelPref::Cheapest, "gemma4:12b", &routing, &open());
        assert_eq!(providers(&cheapest), vec![Provider::Ollama, Provider::Anthropic, Provider::OpenAI, Provider::Google]);
        assert_eq!(cheapest[1].model, "claude-haiku-5-5");

        let pinned = RoutineModelPref::Pinned { provider: Provider::OpenAI, model: "gpt-4.1".into() };
        let chain = build_chain_for_routine(&pinned, "gemma4:12b", &routing, &open());
        assert_eq!(providers(&chain), vec![Provider::OpenAI, Provider::Ollama, Provider::Anthropic, Provider::Google]);
        assert_eq!(chain[0].model, "gpt-4.1");

        let pinned_local = RoutineModelPref::Pinned { provider: Provider::Ollama, model: "llama3:8b".into() };
        let chain = build_chain_for_routine(&pinned_local, "gemma4:12b", &routing, &open());
        assert_eq!(chain[0].provider, Provider::Ollama);
        assert_eq!(chain[0].model, "llama3:8b");
        assert_eq!(chain.iter().filter(|l| l.provider == Provider::Ollama).count(), 1);
    }

    #[test]
    fn a_local_only_routine_uses_the_downloaded_model_and_nothing_off_this_computer() {
        let routing = RoutingConfig { sensitive: true, ..with_whimbrel() };
        TEST_LOCAL_INSTALLED.with(|f| f.set(true));
        for pref in [
            RoutineModelPref::Default,
            RoutineModelPref::Cheapest,
            RoutineModelPref::Pinned { provider: Provider::OpenAI, model: "gpt-4.1".into() },
            RoutineModelPref::Pinned { provider: Provider::Ollama, model: "qwen3:480b-cloud".into() },
        ] {
            let chain = build_chain_for_routine(&pref, "gemma4:12b", &routing, &open());
            assert_eq!(providers(&chain), vec![Provider::Ollama, Provider::Local], "{pref:?}");
            assert_eq!(chain[0].model, "gemma4:12b", "{pref:?}");
            // With an Ollama cloud model set, only the downloaded model is left.
            let chain = build_chain_for_routine(&pref, "qwen3:480b-cloud", &routing, &open());
            assert_eq!(providers(&chain), vec![Provider::Local], "{pref:?}");
        }
        TEST_LOCAL_INSTALLED.with(|f| f.set(false));
    }

    #[test]
    fn a_pinned_provider_without_a_key_falls_through_to_the_standard_chain() {
        let routing = RoutingConfig { openai_key: Some("o".into()), ..RoutingConfig::default() };
        let pinned = RoutineModelPref::Pinned { provider: Provider::Anthropic, model: "claude-sonnet-5".into() };
        assert_eq!(
            providers(&build_chain_for_routine(&pinned, "gemma4:12b", &routing, &open())),
            vec![Provider::Ollama, Provider::OpenAI]
        );
    }

    #[test]
    fn from_json_none_and_malformed_both_yield_defaults() {
        for raw in [None, Some("not json"), Some("{")] {
            let r = RoutingConfig::from_json(raw);
            assert_eq!(r.preferred_provider, "ollama");
            assert!(r.anthropic_key.is_none() && r.openai_key.is_none() && r.google_key.is_none());
            assert!(r.user_daily_cap_cents.is_none() && r.global_daily_cap_cents.is_none());
            assert!(!r.sensitive);
            assert!(r.custom_instructions.is_empty());
        }
    }

    #[test]
    fn typesafe_key_parses_and_blank_or_absent_is_none() {
        let key = |raw: &str| RoutingConfig::from_json(Some(raw)).typesafe_key;
        assert_eq!(key(r#"{"typesafe_key":"ts-1"}"#).as_deref(), Some("ts-1"));
        assert_eq!(key(r#"{"typesafe_key":"  "}"#), None);
        assert_eq!(key(r#"{"typesafe_key":""}"#), None);
        assert_eq!(key("{}"), None);
        assert_eq!(RoutingConfig::default().typesafe_key, None);
    }

    #[test]
    fn from_json_wrong_typed_field_degrades_only_that_field() {
        // The reason this stays a Value walk and not a derive: one bad field must not
        // throw away the user's hosted-provider setup.
        let r = RoutingConfig::from_json(Some(
            r#"{"preferred_provider":"anthropic","preferred_model":"claude-sonnet-5","anthropic_key":"k","sensitive":"yes","user_daily_cap_cents":"lots"}"#,
        ));
        assert_eq!(r.preferred_provider, "anthropic");
        assert_eq!(r.preferred_model, "claude-sonnet-5");
        assert_eq!(r.anthropic_key.as_deref(), Some("k"));
        assert!(!r.sensitive);
        assert!(r.user_daily_cap_cents.is_none());
    }

    #[test]
    fn from_json_trims_instruction_fields() {
        let r = RoutingConfig::from_json(Some(
            r#"{"custom_instructions":"  be terse \n","daily_digest_instructions":"   ","weekly_digest_instructions":"\tweekly\t"}"#,
        ));
        assert_eq!(r.custom_instructions, "be terse");
        assert_eq!(r.daily_digest_instructions, "");
        assert_eq!(r.weekly_digest_instructions, "weekly");
    }

    #[test]
    fn build_chain_is_ollama_only_when_sensitive_even_with_keys() {
        let routing = RoutingConfig {
            anthropic_key: Some("a".into()),
            openai_key: Some("o".into()),
            google_key: Some("g".into()),
            sensitive: true,
            preferred_provider: "anthropic".into(),
            ..RoutingConfig::default()
        };
        assert_eq!(
            providers(&build_chain("gemma4:12b", &routing, &open())),
            vec![llm::Provider::Ollama]
        );
    }

    #[test]
    fn build_chain_default_order_is_ollama_anthropic_openai_google() {
        let routing = RoutingConfig {
            anthropic_key: Some("a".into()),
            openai_key: Some("o".into()),
            google_key: Some("g".into()),
            ..RoutingConfig::default()
        };
        assert_eq!(
            providers(&build_chain("gemma4:12b", &routing, &open())),
            vec![
                llm::Provider::Ollama,
                llm::Provider::Anthropic,
                llm::Provider::OpenAI,
                llm::Provider::Google
            ]
        );
    }

    #[test]
    fn build_chain_puts_a_buildable_preferred_provider_first_with_its_model() {
        let routing = RoutingConfig {
            google_key: Some("g".into()),
            preferred_provider: "google".into(),
            preferred_model: "gemini-2.5-pro".into(),
            ..RoutingConfig::default()
        };
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(
            providers(&chain),
            vec![llm::Provider::Google, llm::Provider::Ollama]
        );
        assert_eq!(chain[0].model, "gemini-2.5-pro");
        assert_eq!(chain[1].model, "gemma4:12b");
    }

    #[test]
    fn build_chain_unbuildable_preference_falls_through_to_ollama_first() {
        let routing = RoutingConfig {
            preferred_provider: "anthropic".into(),
            preferred_model: "claude-sonnet-5".into(),
            openai_key: Some("o".into()),
            ..RoutingConfig::default()
        };
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(
            providers(&chain),
            vec![llm::Provider::Ollama, llm::Provider::OpenAI]
        );
        // The non-preferred hosted fallback uses its hardcoded default model.
        assert_eq!(chain[1].model, "gpt-5.4-mini");
    }

    // Moved verbatim from core/ffi's test module (M3.0, Task 8); the pointer-adapter
    // half of what they used to cover stays in ffi.
    fn test_routing_config(
        preferred_provider: &str,
        preferred_model: &str,
        anthropic_key: Option<&str>,
        openai_key: Option<&str>,
        sensitive: bool,
    ) -> RoutingConfig {
        test_routing_config_with_google(
            preferred_provider,
            preferred_model,
            anthropic_key,
            openai_key,
            None,
            sensitive,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn test_routing_config_with_google(
        preferred_provider: &str,
        preferred_model: &str,
        anthropic_key: Option<&str>,
        openai_key: Option<&str>,
        google_key: Option<&str>,
        sensitive: bool,
    ) -> RoutingConfig {
        RoutingConfig {
            anthropic_key: anthropic_key.map(str::to_string),
            openai_key: openai_key.map(str::to_string),
            google_key: google_key.map(str::to_string),
            typesafe_key: None,
            user_daily_cap_cents: None,
            global_daily_cap_cents: None,
            sensitive,
            preferred_provider: preferred_provider.to_string(),
            preferred_model: preferred_model.to_string(),
            custom_instructions: String::new(),
            daily_digest_instructions: String::new(),
            weekly_digest_instructions: String::new(),
            profile: String::new(),
            cheap_first: true,
            use_local_model: true,
            openrouter_key: None,
            openrouter_model: String::new(),
            openrouter_prices: Default::default(),
            output_language: String::new(),
            ollama_model: String::new(),
            whimbrel_id_token: None,
            whimbrel_device_key: None,
            calendar: None,
            custom_base_url: String::new(),
            custom_model: String::new(),
            custom_api_key: None,
            custom_context_tokens: None,
        }
    }

    #[test]
    fn from_json_reads_openrouter_fields_and_hands_prices_to_the_llm_table() {
        let r = RoutingConfig::from_json(Some(
            r#"{"openrouter_key":"sk-or-1","openrouter_model":" vendor/model ","openrouter_prices":{"vendor/parsed-model":{"in":0.01,"out":0.02},"bad":{"in":"x"}}}"#,
        ));
        assert_eq!(r.openrouter_key.as_deref(), Some("sk-or-1"));
        assert_eq!(r.openrouter_model, "vendor/model");
        assert_eq!(r.openrouter_prices.get("vendor/parsed-model"), Some(&(0.01, 0.02)));
        assert!(!r.openrouter_prices.contains_key("bad"), "a malformed price entry is dropped, not the config");
        assert!((llm::price_rank(llm::Provider::OpenRouter, "vendor/parsed-model") - 0.03).abs() < 1e-9);
        let r = RoutingConfig::from_json(Some("{}"));
        assert!(r.openrouter_key.is_none() && r.openrouter_model.is_empty() && r.openrouter_prices.is_empty());
    }

    #[test]
    fn openrouter_is_last_by_default_first_when_preferred_and_absent_without_a_model() {
        let routing = RoutingConfig { openrouter_key: Some("or".into()), openrouter_model: "vendor/model".into(), ..all_keys() };
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(
            providers(&chain),
            vec![Provider::Ollama, Provider::Anthropic, Provider::OpenAI, Provider::Google, Provider::OpenRouter]
        );
        assert_eq!(chain[4].model, "vendor/model");

        let routing = RoutingConfig { preferred_provider: "openrouter".into(), preferred_model: "vendor/big".into(), ..routing };
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(chain[0].provider, Provider::OpenRouter);
        assert_eq!(chain[0].model, "vendor/big");
        assert_eq!(chain.len(), 5);

        // A key with no pick yet: no link anywhere, preferred or not.
        let routing = RoutingConfig { openrouter_key: Some("or".into()), openrouter_model: String::new(), ..all_keys() };
        assert!(!providers(&build_chain("gemma4:12b", &routing, &open())).contains(&Provider::OpenRouter));
        assert!(!providers(&build_chain_for(TaskKind::TopicName, "gemma4:12b", &routing, &open())).contains(&Provider::OpenRouter));
        let routing = RoutingConfig { preferred_provider: "openrouter".into(), ..routing };
        assert_eq!(build_chain("gemma4:12b", &routing, &open())[0].provider, Provider::Ollama);
    }

    #[test]
    fn light_chain_places_openrouter_by_its_cached_price_and_free_models_first() {
        let routing = RoutingConfig {
            openrouter_key: Some("or".into()),
            openrouter_model: "vendor/model:free".into(),
            ..all_keys()
        };
        let chain = build_chain_for(TaskKind::ConversationTitle, "gemma4:12b", &routing, &open());
        assert_eq!(providers(&chain)[..2], [Provider::Ollama, Provider::OpenRouter]);

        let routing = RoutingConfig {
            openrouter_model: "vendor/pricey".into(),
            openrouter_prices: [("vendor/pricey".to_string(), (1.0, 5.0))].into_iter().collect(),
            ..routing
        };
        llm::set_price_overrides(routing.openrouter_prices.clone());
        let chain = build_chain_for(TaskKind::ConversationTitle, "gemma4:12b", &routing, &open());
        assert_eq!(chain.last().unwrap().provider, Provider::OpenRouter);

        let pinned = RoutineModelPref::try_parse("openrouter/vendor/model:free").unwrap();
        assert_eq!(pinned, RoutineModelPref::Pinned { provider: Provider::OpenRouter, model: "vendor/model:free".into() });
        assert_eq!(pinned.as_string(), "openrouter/vendor/model:free");
    }

    /// Sub-project 2: `preferred_provider`/`preferred_model` reorder the chain instead
    /// of always putting Ollama first; a preference that can't actually be built (no key
    /// saved) falls back to the default Ollama-first order instead of silently dropping
    /// a link; `sensitive` still wins over any preference.
    #[test]
    fn build_chain_honors_preferred_provider_and_falls_back_when_unbuildable() {
        // No keys at all: Ollama-only regardless of preference.
        let routing = test_routing_config("ollama", "", None, None, false);
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].provider, llm::Provider::Ollama);
        assert_eq!(chain[0].model, "gemma4:12b");

        // Both keys present, Ollama preferred: default fixed order (Ollama, Anthropic,
        // OpenAI); hosted links use their hardcoded fallback models since neither is
        // the preference.
        let routing = test_routing_config(
            "ollama",
            "",
            Some("sk-test-fake"),
            Some("sk-test-fake"),
            false,
        );
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(chain.len(), 3);
        assert_eq!(chain[0].provider, llm::Provider::Ollama);
        assert_eq!(chain[1].provider, llm::Provider::Anthropic);
        assert_eq!(chain[1].model, "claude-haiku-5-5");
        assert_eq!(chain[2].provider, llm::Provider::OpenAI);
        assert_eq!(chain[2].model, "gpt-5.4-mini");

        // Anthropic preferred with a key: Anthropic becomes link 0, using the user's
        // actual preferred_model (not the hardcoded fallback) — then the rest in fixed
        // order.
        let routing = test_routing_config(
            "anthropic",
            "claude-sonnet-5",
            Some("sk-test-fake"),
            Some("sk-test-fake"),
            false,
        );
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(chain.len(), 3);
        assert_eq!(chain[0].provider, llm::Provider::Anthropic);
        assert_eq!(chain[0].model, "claude-sonnet-5");
        assert_eq!(chain[1].provider, llm::Provider::Ollama);
        assert_eq!(chain[2].provider, llm::Provider::OpenAI);
        assert_eq!(chain[2].model, "gpt-5.4-mini");

        // Anthropic preferred but NO Anthropic key saved: preference isn't buildable,
        // so it falls back to the default Ollama-first order rather than silently
        // dropping a link.
        let routing = test_routing_config(
            "anthropic",
            "claude-sonnet-5",
            None,
            Some("sk-test-fake"),
            false,
        );
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[0].provider, llm::Provider::Ollama);
        assert_eq!(chain[1].provider, llm::Provider::OpenAI);

        // sensitive=true wins regardless of preference or keys present (FR-CHAT-5
        // local-only mode).
        let routing = test_routing_config(
            "anthropic",
            "claude-sonnet-5",
            Some("sk-test-fake"),
            Some("sk-test-fake"),
            true,
        );
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].provider, llm::Provider::Ollama);
    }

    /// Google is the 4th/last fallback in the default (Ollama-preferred) order --
    /// today's local-first default (Ollama, Anthropic, OpenAI) stays untouched, Google
    /// only ever comes after all three.
    #[test]
    fn build_chain_places_google_fourth_by_default_and_first_when_preferred() {
        let routing = test_routing_config_with_google(
            "ollama",
            "",
            Some("sk-test-fake"),
            Some("sk-test-fake"),
            Some("goog-test-fake"),
            false,
        );
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(chain.len(), 4);
        assert_eq!(chain[0].provider, llm::Provider::Ollama);
        assert_eq!(chain[1].provider, llm::Provider::Anthropic);
        assert_eq!(chain[2].provider, llm::Provider::OpenAI);
        assert_eq!(chain[3].provider, llm::Provider::Google);
        assert_eq!(chain[3].model, "gemini-flash-latest");

        // Google preferred with a key: Google becomes link 0 using the user's actual
        // preferred_model, then the rest in the same fixed order.
        let routing = test_routing_config_with_google(
            "google",
            "gemini-2.5-pro",
            Some("sk-test-fake"),
            Some("sk-test-fake"),
            Some("goog-test-fake"),
            false,
        );
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(chain.len(), 4);
        assert_eq!(chain[0].provider, llm::Provider::Google);
        assert_eq!(chain[0].model, "gemini-2.5-pro");
        assert_eq!(chain[1].provider, llm::Provider::Ollama);
        assert_eq!(chain[2].provider, llm::Provider::Anthropic);
        assert_eq!(chain[3].provider, llm::Provider::OpenAI);

        // Google preferred but no key saved: falls back to the default order, dropping
        // only the unbuildable Google link.
        let routing =
            test_routing_config_with_google("google", "gemini-2.5-pro", None, None, None, false);
        let chain = build_chain("gemma4:12b", &routing, &open());
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].provider, llm::Provider::Ollama);
    }

    #[test]
    fn from_json_defaults_to_ollama_only_on_null_or_malformed_json() {
        let routing = RoutingConfig::from_json(None);
        assert_eq!(routing.preferred_provider, "ollama");
        assert!(routing.anthropic_key.is_none());
        assert!(!routing.sensitive);

        let routing = RoutingConfig::from_json(Some("not valid json"));
        assert_eq!(routing.preferred_provider, "ollama");

        let routing = RoutingConfig::from_json(Some(
            "{\"preferred_provider\":\"anthropic\",\"preferred_model\":\"claude-haiku-4-5\"}",
        ));
        assert_eq!(routing.preferred_provider, "anthropic");
        assert_eq!(routing.preferred_model, "claude-haiku-4-5");
        assert!(routing.anthropic_key.is_none());
        assert_eq!(routing.user_daily_cap_cents, None);
    }

    #[test]
    fn from_json_reads_custom_instructions_and_trims_whitespace_only_to_empty() {
        let routing = RoutingConfig::from_json(None);
        assert_eq!(
            routing.custom_instructions, "",
            "null routing_config_json defaults custom_instructions to empty"
        );

        let routing = RoutingConfig::from_json(Some(
            "{\"custom_instructions\":\"Always answer in bullet points.\"}",
        ));
        assert_eq!(
            routing.custom_instructions,
            "Always answer in bullet points."
        );

        let routing = RoutingConfig::from_json(Some("{\"custom_instructions\":\"   \"}"));
        assert_eq!(
            routing.custom_instructions, "",
            "whitespace-only custom_instructions must trim to empty"
        );
    }

    #[test]
    fn from_json_reads_daily_and_weekly_digest_instructions_and_trims_whitespace_only_to_empty() {
        let routing = RoutingConfig::from_json(None);
        assert_eq!(routing.daily_digest_instructions, "");
        assert_eq!(routing.weekly_digest_instructions, "");

        let routing = RoutingConfig::from_json(Some(
            "{\"daily_digest_instructions\":\"be terse\",\"weekly_digest_instructions\":\"group by project\"}",
        ));
        assert_eq!(routing.daily_digest_instructions, "be terse");
        assert_eq!(routing.weekly_digest_instructions, "group by project");

        let routing = RoutingConfig::from_json(Some(
            "{\"daily_digest_instructions\":\"   \",\"weekly_digest_instructions\":\"   \"}",
        ));
        assert_eq!(routing.daily_digest_instructions, "");
        assert_eq!(routing.weekly_digest_instructions, "");
    }

    #[test]
    fn from_json_reads_and_trims_the_profile_and_defaults_to_empty() {
        assert_eq!(RoutingConfig::from_json(Some(r#"{"profile":"  Role: CFO \n"}"#)).profile, "Role: CFO");
        assert_eq!(RoutingConfig::from_json(Some(r#"{"profile":7}"#)).profile, "");
        assert_eq!(RoutingConfig::from_json(None).profile, "");
    }

    #[test]
    fn from_json_reads_output_language_and_defaults_empty() {
        assert_eq!(RoutingConfig::from_json(None).output_language, "");
        assert_eq!(RoutingConfig::from_json(Some(r#"{"output_language":"es-US"}"#)).output_language, "es-US");
        assert_eq!(RoutingConfig::from_json(Some(r#"{"output_language":5}"#)).output_language, "");
        assert_eq!(RoutingConfig::from_json(Some(r#"{"profile":"Role: CFO"}"#)).output_language, "", "older settings without the key");
    }

    fn excluding_acme() -> Arc<dyn HostedGate> {
        Arc::new(llm::ExclusionSet::new(vec!["Acme".into()]))
    }

    /// Keys for every hosted provider, Whimbrel AI included, and an OpenRouter pick.
    fn every_key() -> RoutingConfig {
        RoutingConfig {
            openrouter_key: Some("r".into()),
            openrouter_model: "vendor/model".into(),
            ..with_whimbrel()
        }
    }

    /// Spec 7.3: every chain function, under every preference that adds a hosted link,
    /// hands back hosted links that refuse a prompt naming an excluded client. A
    /// `GuardedClient` refuses before it touches its inner client, so a `Refused` answer
    /// means no request was made; an unguarded link would try the real provider instead.
    #[test]
    fn every_hosted_constructor_is_guarded() {
        let gate = excluding_acme();
        let pinned = |provider: Provider| RoutineModelPref::Pinned { provider, model: "pinned-model".into() };
        let mut chains: Vec<(String, Vec<llm::ChainLink>)> = Vec::new();
        for preferred in ["ollama", "anthropic", "openai", "google", "openrouter", "whimbrel", "custom"] {
            for cheap_first in [true, false] {
                let routing = RoutingConfig {
                    preferred_provider: preferred.into(),
                    cheap_first,
                    custom_base_url: PUBLIC.into(),
                    custom_model: "my-model".into(),
                    ..every_key()
                };
                let label = |f: &str| format!("{f}, preferred {preferred}, cheap_first {cheap_first}");
                chains.push((label("build_chain"), build_chain("gemma4:12b", &routing, &gate)));
                for task in [TaskKind::Chat, TaskKind::ConversationTitle] {
                    chains.push((label(&format!("build_chain_for {task:?}")), build_chain_for(task, "gemma4:12b", &routing, &gate)));
                }
                let prefs = [RoutineModelPref::Default, RoutineModelPref::Cheapest]
                    .into_iter()
                    .chain([Provider::Anthropic, Provider::OpenAI, Provider::Google, Provider::OpenRouter, Provider::Whimbrel].map(pinned));
                for pref in prefs {
                    chains.push((label(&format!("build_chain_for_routine {pref:?}")), build_chain_for_routine(&pref, "gemma4:12b", &routing, &gate)));
                }
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for (label, chain) in &chains {
            for link in chain.iter().filter(|l| !l.provider.is_local()) {
                seen.insert(link.provider.as_str());
                assert!(
                    matches!(link.client.complete("Prep notes for the ACME renewal"), Err(llm::LlmError::Refused(_))),
                    "{label}: the {} link is not behind the gate",
                    link.provider.as_str()
                );
            }
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), ["anthropic", "custom", "google", "openai", "openrouter", "whimbrel"], "every hosted provider was built");
    }

    /// The raw hosted constructors, the no-op gate, and gate implementations, by name.
    /// TypeSafeClient is not here: its constructors take a gate, so the compiler enforces it.
    const RAW_HOSTED: [&str; 16] = [
        "AnthropicClient::new(",
        "AnthropicClient::whimbrel(",
        "OpenAIClient::new(",
        "OpenAIClient::openrouter(",
        "OpenAIClient::custom(",
        "GoogleClient::new(",
        "AnthropicStreamingClient::new(",
        "AnthropicStreamingClient::whimbrel(",
        "OpenAIStreamingClient::new(",
        "OpenAIStreamingClient::openrouter(",
        "OpenAIStreamingClient::custom(",
        "GoogleStreamingClient::new(",
        "images::generate_image(",
        "images::search_images(",
        "NoExclusions)",
        "HostedGate for ",
    ];

    /// Every place outside tests that may call one, how many times, and why it's safe.
    /// A new call anywhere, an allowed file included, fails until it's guarded and listed.
    const ALLOWED: [(&str, &str, usize); 31] = [
        // hosted_link: the result goes through guard_hosted.
        ("core/api/src/routing.rs", "AnthropicClient::new(", 1),
        ("core/api/src/routing.rs", "AnthropicClient::whimbrel(", 1),
        ("core/api/src/routing.rs", "OpenAIClient::new(", 1),
        ("core/api/src/routing.rs", "OpenAIClient::openrouter(", 1),
        ("core/api/src/routing.rs", "GoogleClient::new(", 1),
        // custom_link: guarded unless the server is this computer.
        ("core/api/src/routing.rs", "OpenAIClient::custom(", 1),
        // start / start_whimbrel: hosted clients go through `guarded`; the `local` arm's
        // OpenAIStreamingClient talks to the on-device model.
        ("core/api/src/inference.rs", "AnthropicStreamingClient::new(", 1),
        ("core/api/src/inference.rs", "AnthropicStreamingClient::whimbrel(", 1),
        ("core/api/src/inference.rs", "OpenAIStreamingClient::new(", 2),
        ("core/api/src/inference.rs", "OpenAIStreamingClient::openrouter(", 1),
        // Guarded unless the server is this computer (`llm::is_hosted`).
        ("core/api/src/inference.rs", "OpenAIStreamingClient::custom(", 1),
        ("core/api/src/inference.rs", "GoogleStreamingClient::new(", 1),
        // The on-device model's OpenAI-compatible endpoint.
        ("core/api/src/local_model.rs", "OpenAIClient::new(", 1),
        // The gate when nothing is excluded.
        ("core/api/src/exclusion.rs", "NoExclusions)", 1),
        // StreamGate: the published gate plus the prompts a prepare marked local-only, for a
        // stream to an Ollama cloud model. It only adds refusals.
        ("core/api/src/exclusion.rs", "HostedGate for ", 1),
        // The only gates: NoExclusions, RefuseAllHosted and ExclusionSet.
        ("core/llm/src/guard.rs", "HostedGate for ", 3),
        // whimbrel_skin_turn: wrapped in GuardedClient before use; the images calls follow
        // hosted_gate_check.
        ("core/ffi/src/lib.rs", "AnthropicClient::new(", 1),
        ("core/ffi/src/lib.rs", "AnthropicClient::whimbrel(", 1),
        ("core/ffi/src/lib.rs", "OpenAIClient::new(", 1),
        ("core/ffi/src/lib.rs", "OpenAIClient::openrouter(", 1),
        ("core/ffi/src/lib.rs", "GoogleClient::new(", 1),
        ("core/ffi/src/lib.rs", "images::search_images(", 1),
        ("core/ffi/src/lib.rs", "images::generate_image(", 1),
        // The Windows skin chat: skin_turn wraps a hosted client in GuardedClient on the
        // store's slow lane; the images commands run gate_check first.
        ("apps/windows/src-tauri/src/commands/skins.rs", "AnthropicClient::new(", 1),
        ("apps/windows/src-tauri/src/commands/skins.rs", "AnthropicClient::whimbrel(", 1),
        ("apps/windows/src-tauri/src/commands/skins.rs", "OpenAIClient::new(", 1),
        ("apps/windows/src-tauri/src/commands/skins.rs", "OpenAIClient::openrouter(", 1),
        ("apps/windows/src-tauri/src/commands/skins.rs", "GoogleClient::new(", 1),
        ("apps/windows/src-tauri/src/commands/skins.rs", "OpenAIClient::custom(", 1),
        ("apps/windows/src-tauri/src/commands/skins.rs", "images::search_images(", 1),
        ("apps/windows/src-tauri/src/commands/skins.rs", "images::generate_image(", 1),
    ];

    /// `path`'s source without its top-level test modules: from a `#[cfg(test)]` line
    /// followed by `mod … {` to the next line that is just `}` (rustfmt's closing brace).
    /// A `}` line inside a test's multi-line string would end the cut early, which can only
    /// make the scan see more, never less.
    fn non_test_source(path: &std::path::Path) -> String {
        let text = std::fs::read_to_string(path).unwrap();
        let mut kept = String::new();
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            let test_mod = line == "#[cfg(test)]" && lines.peek().is_some_and(|next| next.starts_with("mod ") && next.ends_with('{'));
            if test_mod {
                lines.by_ref().find(|l| *l == "}");
            } else {
                kept.push_str(line);
                kept.push('\n');
            }
        }
        kept
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// Spec 7.3: no hosted client is made, and no gate is written, outside the guarded
    /// sites, in every `core` crate (`src` and `examples`; `tests/` and test modules are
    /// test code) and the Windows shell.
    #[test]
    fn no_unguarded_hosted_clients() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        let mut files = Vec::new();
        let mut dirs = vec![repo.join("apps/windows/src-tauri/src")];
        for krate in std::fs::read_dir(repo.join("core")).unwrap() {
            let krate = krate.unwrap().path();
            dirs.extend(["src", "examples"].map(|d| krate.join(d)));
        }
        for dir in dirs.iter().filter(|d| d.is_dir()) {
            rust_files(dir, &mut files);
        }
        assert!(files.len() > 100, "the scan found the sources ({} files)", files.len());
        let mut found = std::collections::BTreeMap::new();
        for path in &files {
            let source = non_test_source(path);
            let rel = path.strip_prefix(repo).unwrap().to_string_lossy().replace('\\', "/");
            for name in RAW_HOSTED {
                // An images call counts whether written `llm::images::generate_image(` or, after
                // a `use`, bare `generate_image(`; its own `fn` line in images.rs does not.
                let bare = name.rsplit("::").next().unwrap();
                let hits = source.matches(name).count().max(if name.starts_with("images::") {
                    source.matches(bare).count() - source.matches(&format!("fn {bare}")).count()
                } else {
                    0
                });
                if hits > 0 {
                    found.insert((rel.clone(), name), hits);
                }
            }
        }
        let allowed: std::collections::BTreeMap<_, _> = ALLOWED.iter().map(|&(f, n, c)| ((f.to_string(), n), c)).collect();
        for site in ["core/api/src/routing.rs", "apps/windows/src-tauri/src/commands/skins.rs"] {
            assert!(found.contains_key(&(site.to_string(), "AnthropicClient::new(")), "the scan sees {site}");
        }
        assert_eq!(found, allowed, "a hosted client is made outside the guarded sites; guard it, then list it here");
    }
}
