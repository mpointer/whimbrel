//! Live model lists from each provider's own model-listing endpoint (M3.0 part 2,
//! Task 5), moved from apps/macos `HostedModelsService.swift`. Network only, no
//! `Store` anywhere; the API key is an argument. Blocking (`ureq`): the shell calls
//! this off its main thread.

use std::time::Duration;

/// Which provider's list to fetch. `base_url` overrides the provider's default host
/// (Ollama's is `http://localhost:11434`; the others' are their public APIs) and is
/// otherwise a test-only hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostedProvider {
    Anthropic,
    OpenAi,
    Google,
    Ollama,
    OpenRouter,
}

impl HostedProvider {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "anthropic" => Some(Self::Anthropic),
            "openai" => Some(Self::OpenAi),
            "google" => Some(Self::Google),
            "ollama" => Some(Self::Ollama),
            "openrouter" => Some(Self::OpenRouter),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic",
            Self::OpenAi => "OpenAI",
            Self::Google => "Google",
            Self::Ollama => "Ollama",
            Self::OpenRouter => "OpenRouter",
        }
    }

    fn default_base_url(self) -> &'static str {
        match self {
            Self::Anthropic => "https://api.anthropic.com",
            Self::OpenAi => "https://api.openai.com",
            Self::Google => "https://generativelanguage.googleapis.com",
            Self::Ollama => "http://localhost:11434",
            Self::OpenRouter => "https://openrouter.ai",
        }
    }
}

/// One OpenRouter catalogue entry: the namespaced id and its price in cents per 1K
/// tokens, as `llm`'s table counts. `:free` models come back at zero.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct OpenRouterModel {
    pub id: String,
    pub in_cents_per_1k: f64,
    pub out_cents_per_1k: f64,
}

/// OpenRouter's catalogue with prices, for the model picker and the price cache the
/// shell stores in the routing config. `fetch_models(HostedProvider::OpenRouter, ..)`
/// is the ids-only view of the same list.
pub fn fetch_openrouter_catalog(api_key: &str, base_url: Option<&str>) -> Result<Vec<OpenRouterModel>, String> {
    let body = fetch_body(HostedProvider::OpenRouter, api_key, base_url).map_err(|e| e.message)?;
    parse_openrouter_catalog(&body)
}

/// OpenRouter prices are dollars per token as strings (`"0.0000005"`); this table is
/// cents per 1K, so multiply by 100 and by 1000.
pub fn parse_openrouter_catalog(body: &serde_json::Value) -> Result<Vec<OpenRouterModel>, String> {
    let malformed = || "OpenRouter model list response had an unexpected shape.".to_string();
    let per_token_to_cents_per_1k = |v: &serde_json::Value| -> Option<f64> {
        let dollars = match v {
            serde_json::Value::String(s) => s.trim().parse::<f64>().ok()?,
            serde_json::Value::Number(n) => n.as_f64()?,
            _ => return None,
        };
        Some(dollars * 100.0 * 1000.0)
    };
    let mut models: Vec<OpenRouterModel> = body["data"]
        .as_array()
        .ok_or_else(malformed)?
        .iter()
        .map(|m| {
            let id = m["id"].as_str().map(str::to_string).ok_or_else(malformed)?;
            let input = per_token_to_cents_per_1k(&m["pricing"]["prompt"]).unwrap_or(0.0);
            let output = per_token_to_cents_per_1k(&m["pricing"]["completion"]).unwrap_or(0.0);
            Ok(OpenRouterModel { id, in_cents_per_1k: input, out_cents_per_1k: output })
        })
        .collect::<Result<_, String>>()?;
    models.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(models)
}

/// OpenAI's `/v1/models` lists every model family with no capability flag; exclude
/// the obviously non-chat ones by id substring rather than pinning chat model names,
/// so new chat models show up without a code change.
const OPENAI_EXCLUDED_SUBSTRINGS: [&str; 9] = [
    "whisper", "tts", "embedding", "dall-e", "moderation", "davinci", "babbage", "ada", "curie",
];

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Fetches the sorted model ids the user can pick for `provider`. `api_key` is ignored
/// for Ollama (a local, unauthenticated server). The error string is display-ready.
pub fn fetch_models(provider: HostedProvider, api_key: &str, base_url: Option<&str>) -> Result<Vec<String>, String> {
    let body = fetch_body(provider, api_key, base_url).map_err(|e| e.message)?;
    parse_models(provider, &body)
}

/// The Ollama model to use instead of `configured`, when there should be one: the user never
/// picked a model (`user_chose` false, so `configured` is the app's default) and that default
/// isn't among `installed` (Ollama's `/api/tags`, as [`fetch_models`] returns it). Then the first
/// installed model. `None` keeps `configured`: a model the user chose is never swapped (the
/// provider-failure message says how to fix it), and with nothing installed there is no choice.
/// First support case (2026-11-05): the default `gemma4:12b` wasn't pulled, so every summary
/// failed though other models were installed.
pub fn installed_ollama_choice(configured: &str, user_chose: bool, installed: &[String]) -> Option<String> {
    if user_chose || installed.is_empty() {
        return None;
    }
    // Ollama lists "name:tag"; a name without a tag means ":latest".
    let canonical = |m: &str| if m.contains(':') { m.to_string() } else { format!("{m}:latest") };
    let want = canonical(configured.trim());
    if installed.iter().any(|m| canonical(m) == want) {
        return None;
    }
    installed.first().cloned()
}

/// What saving a key found out, for the key row. `Valid` carries the model list the
/// picker fills from (and, for OpenRouter, the prices the shell caches).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum KeyCheck {
    Valid { models: Vec<String>, #[serde(skip_serializing_if = "Vec::is_empty")] prices: Vec<OpenRouterModel> },
    /// 401 or 403: the provider rejected the key.
    Refused { message: String },
    /// No answer at all. The key is still worth saving; models load when online.
    Unreachable { message: String },
    /// Any other failure, with the display-ready message.
    Other { message: String },
}


impl KeyCheck {
    /// The stable code and params a shell localizes the message from. `provider` is the
    /// one `validate_key` checked (the variants do not carry it). `None` for `Valid`
    /// (the shell writes that line) and `Other` (a free-form fetch error).
    pub fn user_code(&self, provider: HostedProvider) -> Option<(&'static str, serde_json::Value)> {
        let code = match self {
            KeyCheck::Refused { .. } => "key_refused",
            KeyCheck::Unreachable { .. } => "key_unreachable",
            KeyCheck::Valid { .. } | KeyCheck::Other { .. } => return None,
        };
        Some((code, serde_json::json!({ "provider": provider.label() })))
    }

    /// The `Refused` or `Unreachable` message in `lang` (a UI language tag; `""` is English).
    /// `provider` is the one `validate_key` checked. `None` for `Valid` and `Other`, whose
    /// text the shell already has.
    pub fn user_message_in(&self, provider: HostedProvider, lang: &str) -> Option<String> {
        let key = match self {
            KeyCheck::Refused { .. } => crate::l10n::keys::KEY_REFUSED,
            KeyCheck::Unreachable { .. } => crate::l10n::keys::KEY_UNREACHABLE,
            KeyCheck::Valid { .. } | KeyCheck::Other { .. } => return None,
        };
        Some(crate::l10n::text(lang, key, &[("provider", provider.label())]))
    }
}

/// Validates `api_key` by fetching `provider`'s model list, mapping the outcome to the
/// three things the key row says. BLOCKING, like `fetch_models`.
pub fn validate_key(provider: HostedProvider, api_key: &str, base_url: Option<&str>) -> KeyCheck {
    let name = provider.label();
    let body = match fetch_body(provider, api_key, base_url) {
        Ok(body) => body,
        Err(FetchError { status: Some(401 | 403), .. }) => {
            return KeyCheck::Refused { message: crate::l10n::text("", crate::l10n::keys::KEY_REFUSED, &[("provider", name)]) }
        }
        Err(FetchError { status: None, .. }) => {
            return KeyCheck::Unreachable { message: crate::l10n::text("", crate::l10n::keys::KEY_UNREACHABLE, &[("provider", name)]) }
        }
        Err(FetchError { message, .. }) => return KeyCheck::Other { message },
    };
    let prices = if provider == HostedProvider::OpenRouter { parse_openrouter_catalog(&body).unwrap_or_default() } else { Vec::new() };
    match parse_models(provider, &body) {
        Ok(models) => KeyCheck::Valid { models, prices },
        Err(message) => KeyCheck::Other { message },
    }
}

/// What the user's own server said, for its settings card.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CustomServerCheck {
    /// Where the address is, once that is known.
    pub scope: Option<llm::custom_server::HostScope>,
    /// The models the server lists, sorted.
    pub models: Vec<String>,
    /// A stable code for a shell to word: one of `llm::custom_server::AddressProblem::code`'s,
    /// or `refused` (401 or 403), `unreachable`, `no_model_list` (it answered, but not with an
    /// OpenAI-style list, which not every server has). `None` when the list was read.
    pub problem: Option<&'static str>,
}

/// Asks the server at `address` for its models. BLOCKING, like [`fetch_models`]. The connection
/// follows the same rules as a real request (`llm::custom_server`).
pub fn check_custom_server(address: &str, api_key: Option<&str>) -> CustomServerCheck {
    let mut check = CustomServerCheck { scope: None, models: Vec::new(), problem: None };
    let located = llm::CustomServer::parse(address).and_then(|s| s.locate().map(|l| (s, l.scope)));
    let (server, scope) = match located {
        Ok(found) => found,
        Err(problem) => return CustomServerCheck { problem: Some(problem.code()), ..check },
    };
    check.scope = Some(scope);
    match custom_models_body(&server, api_key, Duration::from_secs(10), REQUEST_TIMEOUT, None) {
        // Every id the server lists: it runs what the user put there, so none is filtered out.
        Ok(body) => match body["data"].as_array() {
            Some(data) => {
                check.models = data.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
                check.models.sort();
            }
            None => check.problem = Some("no_model_list"),
        },
        Err(problem) => check.problem = Some(problem),
    }
    check
}

/// `GET {base}/v1/models` on the user's own server, through its checked agent, with its key if it has one. Sends
/// nothing else. The body is `Null` when it is not JSON; the error is a [`CustomServerCheck::problem`] code. `limit`, a
/// total deadline for the whole request and a cap on the body's bytes, makes a slow or huge answer an `unreachable`.
fn custom_models_body(
    server: &llm::CustomServer,
    api_key: Option<&str>,
    connect: Duration,
    read: Duration,
    limit: Option<(Duration, u64)>,
) -> Result<serde_json::Value, &'static str> {
    let agent = server.agent(connect, read).map_err(|_| "unreachable")?;
    let mut request = agent.get(&format!("{}/v1/models", server.base_url()));
    if let Some((deadline, _)) = limit {
        request = request.timeout(deadline);
    }
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        request = request.set("Authorization", &format!("Bearer {key}"));
    }
    match request.call() {
        Ok(response) => match limit {
            None => Ok(response.into_json::<serde_json::Value>().unwrap_or_default()),
            Some((_, cap)) => {
                use std::io::Read;
                let mut bytes = Vec::new();
                response.into_reader().take(cap + 1).read_to_end(&mut bytes).map_err(|_| "unreachable")?;
                if bytes.len() as u64 > cap {
                    return Err("unreachable");
                }
                Ok(serde_json::from_slice(&bytes).unwrap_or_default())
            }
        },
        Err(ureq::Error::Status(401 | 403, _)) => Err("refused"),
        Err(ureq::Error::Status(..)) => Err("no_model_list"),
        Err(ureq::Error::Transport(_)) => Err("unreachable"),
    }
}

/// The fields a server may give a model's context window in: none is in OpenAI's list, so each is some server's own.
const CONTEXT_WINDOW_FIELDS: [&str; 5] = ["context_window", "context_length", "max_model_len", "max_context_length", "n_ctx"];

/// The context window in tokens a `/v1/models` body reports for `model`: on the entry whose id is exactly `model`, any of
/// [`CONTEXT_WINDOW_FIELDS`] at its top level or under `meta`, a positive integer. Several disagreeing give the smallest.
pub fn parse_context_window(body: &serde_json::Value, model: &str) -> Option<usize> {
    let entry = body["data"].as_array()?.iter().find(|m| m["id"].as_str() == Some(model))?;
    [entry, &entry["meta"]]
        .into_iter()
        .flat_map(|e| CONTEXT_WINDOW_FIELDS.iter().map(move |f| &e[*f]))
        .filter_map(|v| v.as_u64().filter(|&n| n > 0))
        .min()
        .and_then(|n| usize::try_from(n).ok())
}

/// The longest an Ask waits for the window, name lookup and the whole answer included.
const WINDOW_LOOKUP_DEADLINE: Duration = Duration::from_secs(3);
/// The most of a model list the lookup reads: a longer one gives no window.
const WINDOW_BODY_CAP: u64 = 1 << 20;

/// How long a window the server reported stands in for the next lookup: the server may restart with another size.
const WINDOW_FOUND_FRESH: Duration = Duration::from_secs(10 * 60);
/// How long a lookup that found none (an error, a timeout, no field) does, so a down server costs an Ask little.
const WINDOW_MISSING_FRESH: Duration = Duration::from_secs(60);

fn window_still_fresh(found: bool, age: Duration) -> bool {
    age < if found { WINDOW_FOUND_FRESH } else { WINDOW_MISSING_FRESH }
}

/// Per (address, model): when the lookup that wrote the entry started, and what it found.
type WindowCache = std::sync::Mutex<std::collections::HashMap<(String, String), (std::time::Instant, Option<usize>)>>;

/// Test seam: lookups to these addresses wait 10 s before the request starts, as a hung name lookup would.
#[cfg(test)]
fn slow_hosts() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static HOSTS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    HOSTS.get_or_init(Default::default)
}

fn window_cache() -> &'static WindowCache {
    static CACHE: std::sync::OnceLock<WindowCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The cache, also after a thread panicked holding it: it holds only plain values, so an Ask never panics on it.
fn window_cache_guard() -> std::sync::MutexGuard<'static, std::collections::HashMap<(String, String), (std::time::Instant, Option<usize>)>> {
    window_cache().lock().unwrap_or_else(|e| e.into_inner())
}

/// Stores what the lookup started at `started` found, unless a later lookup already wrote the entry. `over_own`
/// lets a lookup's own answer replace the miss written when the Ask stopped waiting for it.
fn record_window(key: (String, String), started: std::time::Instant, window: Option<usize>, over_own: bool) {
    let mut cache = window_cache_guard();
    let keep = cache.get(&key).is_some_and(|&(at, _)| at > started || (at == started && !over_own));
    if !keep {
        cache.insert(key, (started, window));
    }
}

/// The context window the user's own server reports for `model` ([`parse_context_window`]), `None` when it reports none
/// or does not answer. BLOCKING for at most [`WINDOW_LOOKUP_DEADLINE`], and the answer is kept in memory per address and
/// model ([`WINDOW_FOUND_FRESH`], [`WINDOW_MISSING_FRESH`]). Only the key goes with the request.
pub fn custom_context_window(server: &llm::CustomServer, model: &str, api_key: Option<&str>) -> Option<usize> {
    let key = (server.base_url().to_string(), model.to_string());
    if let Some(&(at, window)) = window_cache_guard().get(&key) {
        if window_still_fresh(window.is_some(), at.elapsed()) {
            return window;
        }
    }
    // The request runs on its own thread so the name lookup, which ureq's deadline does not cover, cannot hold the Ask:
    // the Ask stops waiting at the deadline, and a lookup that finishes later still fills the cache.
    let (tx, rx) = std::sync::mpsc::channel();
    let (server, model_owned, api_key) = (server.clone(), model.to_string(), api_key.map(String::from));
    let thread_key = key.clone();
    let started = std::time::Instant::now();
    std::thread::spawn(move || {
        #[cfg(test)]
        if slow_hosts().lock().unwrap_or_else(|e| e.into_inner()).contains(server.base_url()) {
            std::thread::sleep(Duration::from_secs(10));
        }
        let window = custom_models_body(&server, api_key.as_deref(), Duration::from_secs(1), WINDOW_LOOKUP_DEADLINE, Some((WINDOW_LOOKUP_DEADLINE, WINDOW_BODY_CAP)))
            .ok()
            .and_then(|body| parse_context_window(&body, &model_owned));
        record_window(thread_key, started, window, true);
        let _ = tx.send(window);
    });
    rx.recv_timeout(WINDOW_LOOKUP_DEADLINE).unwrap_or_else(|_| {
        // Kept as a miss, over any older entry, so the next Ask does not wait again; the late answer, if any, replaces it.
        record_window(key, started, None, false);
        None
    })
}

/// A failed model-list fetch: `status` is the HTTP status when the provider answered,
/// `None` when nothing did; `message` is display-ready either way.
struct FetchError {
    status: Option<u16>,
    message: String,
}

fn fetch_body(provider: HostedProvider, api_key: &str, base_url: Option<&str>) -> Result<serde_json::Value, FetchError> {
    let base = base_url.unwrap_or(provider.default_base_url()).trim_end_matches('/');
    let agent = ureq::AgentBuilder::new().timeout(REQUEST_TIMEOUT).build();
    let request = match provider {
        HostedProvider::Anthropic => agent
            .get(&format!("{base}/v1/models"))
            .set("x-api-key", api_key)
            .set("anthropic-version", "2023-06-01"),
        HostedProvider::OpenAi => agent
            .get(&format!("{base}/v1/models"))
            .set("Authorization", &format!("Bearer {api_key}")),
        // Google's ListModels takes its key as a query parameter (its own API shape).
        HostedProvider::Google => agent.get(&format!("{base}/v1beta/models")).query("key", api_key),
        HostedProvider::Ollama => agent.get(&format!("{base}/api/tags")),
        // The catalogue is public, but a key makes the response reflect the account
        // (and a bad key is refused), which is what validation on save needs.
        HostedProvider::OpenRouter => agent
            .get(&format!("{base}/api/v1/models"))
            .set("Authorization", &format!("Bearer {api_key}")),
    };
    match request.call() {
        Ok(response) => response.into_json().map_err(|_| FetchError {
            status: Some(200),
            message: format!("{} model list response was not valid JSON.", provider.label()),
        }),
        Err(ureq::Error::Status(status, _)) => Err(FetchError {
            status: Some(status),
            message: format!("{} model list request failed (status {status}).", provider.label()),
        }),
        Err(ureq::Error::Transport(_)) => Err(FetchError {
            status: None,
            message: format!("{} model list request failed (status -1).", provider.label()),
        }),
    }
}

/// The provider-specific decoding and filtering, separated so it is testable without
/// a server.
pub fn parse_models(provider: HostedProvider, body: &serde_json::Value) -> Result<Vec<String>, String> {
    let malformed = || format!("{} model list response had an unexpected shape.", provider.label());
    let mut ids: Vec<String> = match provider {
        HostedProvider::Anthropic => body["data"]
            .as_array()
            .ok_or_else(malformed)?
            .iter()
            .map(|m| m["id"].as_str().map(str::to_string).ok_or_else(malformed))
            .collect::<Result<_, _>>()?,
        HostedProvider::OpenAi => body["data"]
            .as_array()
            .ok_or_else(malformed)?
            .iter()
            .map(|m| m["id"].as_str().map(str::to_string).ok_or_else(malformed))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|id| !OPENAI_EXCLUDED_SUBSTRINGS.iter().any(|s| id.contains(s)))
            .collect(),
        // Names come back prefixed `models/`; strip it so the stored id matches what
        // the Google client expects. Keep only models that support generateContent.
        HostedProvider::Google => body["models"]
            .as_array()
            .ok_or_else(malformed)?
            .iter()
            .filter(|m| {
                m["supportedGenerationMethods"]
                    .as_array()
                    .is_some_and(|methods| methods.iter().any(|x| x == "generateContent"))
            })
            .map(|m| {
                m["name"]
                    .as_str()
                    .map(|n| n.strip_prefix("models/").unwrap_or(n).to_string())
                    .ok_or_else(malformed)
            })
            .collect::<Result<_, _>>()?,
        HostedProvider::Ollama => body["models"]
            .as_array()
            .ok_or_else(malformed)?
            .iter()
            .map(|m| m["name"].as_str().map(str::to_string).ok_or_else(malformed))
            .collect::<Result<_, _>>()?,
        HostedProvider::OpenRouter => parse_openrouter_catalog(body)?.into_iter().map(|m| m.id).collect(),
    };
    ids.sort();
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn a_missing_default_ollama_model_gives_way_to_an_installed_one() {
        let installed = vec!["llama3.2:3b".to_string(), "qwen3:8b".to_string()];
        assert_eq!(installed_ollama_choice("gemma4:12b", false, &installed).as_deref(), Some("llama3.2:3b"));
        assert_eq!(installed_ollama_choice("gemma4:12b", true, &installed), None, "a model the user chose is kept");
        assert_eq!(installed_ollama_choice("qwen3:8b", false, &installed), None, "the default is installed");
        assert_eq!(installed_ollama_choice("gemma4:12b", false, &[]), None, "nothing installed: nothing to pick");
        let latest = vec!["mistral:latest".to_string()];
        assert_eq!(installed_ollama_choice("mistral", false, &latest), None, "no tag means :latest");
    }

    /// One-shot server: records the request head, replies with `status` and `body`.
    fn serve(status: u16, body: &str) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        let body = body.to_string();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
            let _ = stream.write_all(
                format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes(),
            );
        });
        (url, rx)
    }

    #[test]
    fn anthropic_sends_key_headers_and_returns_sorted_ids() {
        let (url, rx) = serve(200, r#"{"data":[{"id":"claude-b"},{"id":"claude-a"}]}"#);
        let ids = fetch_models(HostedProvider::Anthropic, "sk-test", Some(&url)).unwrap();
        assert_eq!(ids, ["claude-a", "claude-b"]);
        let head = rx.recv().unwrap();
        assert!(head.starts_with("GET /v1/models "), "{head}");
        assert!(head.contains("x-api-key: sk-test"), "{head}");
        assert!(head.contains("anthropic-version: 2023-06-01"), "{head}");
    }

    #[test]
    fn openai_sends_bearer_and_filters_non_chat_families() {
        let (url, rx) = serve(
            200,
            r#"{"data":[{"id":"gpt-5"},{"id":"whisper-1"},{"id":"text-embedding-3-small"},{"id":"dall-e-3"},{"id":"tts-1"},{"id":"gpt-4.1-mini"},{"id":"omni-moderation-latest"},{"id":"davinci-002"},{"id":"babbage-002"},{"id":"ada"},{"id":"curie"}]}"#,
        );
        let ids = fetch_models(HostedProvider::OpenAi, "sk-o", Some(&url)).unwrap();
        assert_eq!(ids, ["gpt-4.1-mini", "gpt-5"]);
        let head = rx.recv().unwrap();
        assert!(head.contains("Authorization: Bearer sk-o"), "{head}");
    }

    #[test]
    fn google_uses_query_key_strips_models_prefix_and_keeps_generate_content_only() {
        let (url, rx) = serve(
            200,
            r#"{"models":[{"name":"models/gemini-2.5-flash","supportedGenerationMethods":["generateContent","countTokens"]},{"name":"models/embedding-001","supportedGenerationMethods":["embedContent"]},{"name":"models/no-methods"},{"name":"gemini-plain","supportedGenerationMethods":["generateContent"]}]}"#,
        );
        let ids = fetch_models(HostedProvider::Google, "g-key", Some(&url)).unwrap();
        assert_eq!(ids, ["gemini-2.5-flash", "gemini-plain"]);
        let head = rx.recv().unwrap();
        assert!(head.starts_with("GET /v1beta/models?key=g-key "), "{head}");
    }

    #[test]
    fn ollama_lists_pulled_models_from_api_tags_without_a_key() {
        let (url, rx) = serve(200, r#"{"models":[{"name":"llama3:8b"},{"name":"gemma:2b"}]}"#);
        let ids = fetch_models(HostedProvider::Ollama, "", Some(&url)).unwrap();
        assert_eq!(ids, ["gemma:2b", "llama3:8b"]);
        let head = rx.recv().unwrap();
        assert!(head.starts_with("GET /api/tags "), "{head}");
        assert!(!head.to_lowercase().contains("authorization"));
    }

    #[test]
    fn a_custom_server_check_lists_models_and_names_each_problem() {
        use llm::custom_server::HostScope;
        let (url, rx) = serve(200, r#"{"object":"list","data":[{"id":"b-embedding"},{"id":"a"}]}"#);
        let check = check_custom_server(&format!("{url}/v1/"), None);
        assert_eq!(check, CustomServerCheck { scope: Some(HostScope::ThisComputer), models: vec!["a".into(), "b-embedding".into()], problem: None });
        let head = rx.recv().unwrap();
        assert!(head.starts_with("GET /v1/models "), "{head}");
        assert!(!head.to_lowercase().contains("authorization"), "no key, no header: {head}");

        let (url, rx) = serve(200, r#"{"data":[]}"#);
        assert_eq!(check_custom_server(&url, Some(" k ")).problem, None);
        assert!(rx.recv().unwrap().contains("Authorization: Bearer k\r\n"));

        for (status, body, problem) in [(401, "{}", "refused"), (404, "{}", "no_model_list"), (200, "hello", "no_model_list"), (307, "{}", "no_model_list")] {
            let (url, _rx) = serve(status, body);
            assert_eq!(check_custom_server(&url, None).problem, Some(problem), "{status} {body}");
        }
        assert_eq!(check_custom_server("http://127.0.0.1:1", None).problem, Some("unreachable"));
        let public = check_custom_server("http://8.8.8.8", None);
        assert_eq!((public.scope, public.problem), (None, Some("needs_https")));
        assert_eq!(check_custom_server("nonsense://", None).problem, Some("invalid"));
    }

    #[test]
    fn a_models_list_gives_the_configured_models_context_window() {
        let window = |body: serde_json::Value| parse_context_window(&body, "qwen");
        let one = |entry: serde_json::Value| window(serde_json::json!({"object": "list", "data": [entry]}));
        assert_eq!(one(serde_json::json!({"id": "qwen", "context_window": 131072})), Some(131_072));
        assert_eq!(one(serde_json::json!({"id": "qwen", "max_model_len": 32768})), Some(32_768));
        assert_eq!(one(serde_json::json!({"id": "qwen", "context_length": 8192})), Some(8_192));
        assert_eq!(one(serde_json::json!({"id": "qwen", "max_context_length": 4096})), Some(4_096));
        assert_eq!(one(serde_json::json!({"id": "qwen", "n_ctx": 2048})), Some(2_048));
        assert_eq!(one(serde_json::json!({"id": "qwen", "meta": {"n_ctx": 65536}})), Some(65_536));
        // The user's own server reports all three; several disagreeing take the smallest.
        assert_eq!(one(serde_json::json!({"id": "qwen", "context_window": 131072, "context_length": 131072, "max_model_len": 131072})), Some(131_072));
        assert_eq!(one(serde_json::json!({"id": "qwen", "context_window": 131072, "max_model_len": 16384, "meta": {"n_ctx": 32768}})), Some(16_384));
        // Another model's window is not this one's, and no near match is guessed.
        assert_eq!(window(serde_json::json!({"data": [{"id": "other", "context_window": 131072}, {"id": "qwen"}]})), None);
        assert_eq!(window(serde_json::json!({"data": [{"id": "qwen:latest", "context_window": 131072}]})), None);
        assert_eq!(window(serde_json::json!({"data": [{"id": "other", "context_window": 4096}, {"id": "qwen", "context_window": 131072}]})), Some(131_072));
        for bad in [serde_json::json!(0), serde_json::json!(-4096), serde_json::json!("131072"), serde_json::json!(1.5), serde_json::Value::Null] {
            assert_eq!(one(serde_json::json!({"id": "qwen", "context_window": bad})), None, "{bad}");
        }
        assert_eq!(one(serde_json::json!({"id": "qwen", "context_window": 0, "n_ctx": 8192})), Some(8_192), "a bad field is skipped, not fatal");
        assert_eq!(one(serde_json::json!({"id": "qwen"})), None);
        assert_eq!(window(serde_json::json!({"models": []})), None);
    }

    #[test]
    fn a_found_window_is_kept_ten_minutes_and_a_miss_one() {
        let min = Duration::from_secs(60);
        assert!(window_still_fresh(true, 9 * min));
        assert!(!window_still_fresh(true, 10 * min));
        assert!(window_still_fresh(false, Duration::from_secs(59)));
        assert!(!window_still_fresh(false, min));
    }

    fn custom(url: &str) -> llm::CustomServer {
        llm::CustomServer::parse(url).unwrap()
    }

    #[test]
    fn the_window_lookup_asks_the_users_server_once_and_keeps_the_answer() {
        // Each server has its own model id: the cache is per address and model, and a freed port can be handed out again.
        let body = r#"{"object":"list","data":[{"id":"lookup-a","context_window":131072,"context_length":131072,"max_model_len":131072}]}"#;
        let (url, rx) = serve(200, body);
        assert_eq!(custom_context_window(&custom(&url), "lookup-a", Some(" k ")), Some(131_072));
        let head = rx.recv().unwrap();
        assert!(head.starts_with("GET /v1/models "), "{head}");
        assert!(head.contains("Authorization: Bearer k\r\n"), "the same key the model list sends: {head}");
        // The one-shot server is gone, so only the cache can answer.
        assert_eq!(custom_context_window(&custom(&format!("{url}/v1")), "lookup-a", Some("k")), Some(131_072));
        assert!(rx.try_recv().is_err(), "no second request");

        let (url, _rx) = serve(404, "{}");
        assert_eq!(custom_context_window(&custom(&url), "lookup-404", None), None);
        let (url, _rx) = serve(200, r#"{"data":[{"id":"lookup-bare"}]}"#);
        assert_eq!(custom_context_window(&custom(&url), "lookup-bare", None), None);
        assert_eq!(custom_context_window(&custom("http://127.0.0.1:1"), "lookup-closed", None), None);
    }

    #[test]
    fn a_server_that_never_answers_costs_the_ask_at_most_a_few_seconds() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let Ok((_stream, _)) = listener.accept() else { return };
            std::thread::sleep(Duration::from_secs(8));
        });
        let started = std::time::Instant::now();
        assert_eq!(custom_context_window(&custom(&url), "lookup-hang", None), None);
        assert!(started.elapsed() < Duration::from_millis(3_500), "{:?}", started.elapsed());
        // The miss is kept too, so the next Ask does not wait again.
        let started = std::time::Instant::now();
        assert_eq!(custom_context_window(&custom(&url), "lookup-hang", None), None);
        assert!(started.elapsed() < Duration::from_millis(100), "{:?}", started.elapsed());
    }

    /// A server that sends its headers and then one byte of body every 200 ms, for up to 10 s.
    fn drip() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100000\r\n\r\n");
            for _ in 0..50 {
                if stream.write_all(b" ").and_then(|_| stream.flush()).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        url
    }

    #[test]
    fn a_server_that_drips_its_answer_is_given_up_on_within_the_deadline() {
        let url = drip();
        let started = std::time::Instant::now();
        assert_eq!(custom_context_window(&custom(&url), "lookup-drip", None), None);
        assert!(started.elapsed() < Duration::from_millis(3_500), "{:?}", started.elapsed());
        let started = std::time::Instant::now();
        assert_eq!(custom_context_window(&custom(&url), "lookup-drip", None), None, "kept as a miss");
        assert!(started.elapsed() < Duration::from_millis(100), "{:?}", started.elapsed());
    }

    #[test]
    fn a_models_list_larger_than_the_cap_gives_no_window() {
        let padding = " ".repeat(WINDOW_BODY_CAP as usize);
        let body = format!(r#"{{"data":[{{"id":"lookup-big","context_window":131072}}]}}{padding}"#);
        let (url, _rx) = serve(200, &body);
        assert_eq!(custom_context_window(&custom(&url), "lookup-big", None), None);
        // A body within the cap is read.
        let fits = format!(r#"{{"data":[{{"id":"lookup-fits","context_window":131072}}]}}{}"#, " ".repeat(1000));
        let (url, _rx) = serve(200, &fits);
        assert_eq!(custom_context_window(&custom(&url), "lookup-fits", None), Some(131_072));
    }

    /// A bound port that never accepts, and its address made slow before any request starts, as a hung name lookup is.
    fn slow_to_resolve() -> (std::net::TcpListener, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        slow_hosts().lock().unwrap_or_else(|e| e.into_inner()).insert(custom(&url).base_url().to_string());
        (listener, url)
    }

    #[test]
    fn the_ask_stops_waiting_at_the_deadline_even_before_the_request_starts() {
        let (_listener, url) = slow_to_resolve();
        let started = std::time::Instant::now();
        assert_eq!(custom_context_window(&custom(&url), "lookup-slow-name", None), None);
        assert!(started.elapsed() < Duration::from_millis(3_500), "{:?}", started.elapsed());
    }

    #[test]
    fn a_timed_out_lookup_replaces_a_stale_entry_with_a_miss() {
        let (listener, url) = slow_to_resolve();
        for (model, stale) in [("lookup-stale-found", (Duration::from_secs(11 * 60), Some(131_072))), ("lookup-stale-miss", (Duration::from_secs(61), None))] {
            let key = (custom(&url).base_url().to_string(), model.to_string());
            let at = std::time::Instant::now().checked_sub(stale.0).expect("the clock has run long enough");
            window_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(key, (at, stale.1));
            assert_eq!(custom_context_window(&custom(&url), model, None), None, "{model}: the stale entry is not used");
            let started = std::time::Instant::now();
            assert_eq!(custom_context_window(&custom(&url), model, None), None, "{model}");
            assert!(started.elapsed() < Duration::from_millis(100), "{model}: {:?}", started.elapsed());
        }
        assert!(listener.accept().is_err(), "no connection was made");
    }

    #[test]
    fn a_late_answer_never_replaces_a_newer_one() {
        let key = || ("http://order.test".to_string(), "lookup-order".to_string());
        let read = || window_cache_guard().get(&key()).map(|&(_, w)| w);
        let t0 = std::time::Instant::now();
        let (t1, t2) = (t0 + Duration::from_millis(1), t0 + Duration::from_millis(2));
        record_window(key(), t1, Some(8_192), true);
        record_window(key(), t0, Some(131_072), true);
        assert_eq!(read(), Some(Some(8_192)), "an older lookup finishing late");
        record_window(key(), t1, None, false);
        assert_eq!(read(), Some(Some(8_192)), "the timeout miss does not replace the answer that already came");
        record_window(key(), t2, None, false);
        record_window(key(), t2, Some(4_096), true);
        assert_eq!(read(), Some(Some(4_096)), "a lookup's own answer replaces its timeout miss");
    }

    #[test]
    fn openrouter_sends_bearer_and_parses_ids_with_prices_in_cents_per_1k() {
        let (url, rx) = serve(
            200,
            r#"{"data":[{"id":"vendor/big","pricing":{"prompt":"0.000003","completion":"0.000015"}},{"id":"vendor/small:free","pricing":{"prompt":"0","completion":"0"}},{"id":"vendor/odd","pricing":{"prompt":null}}]}"#,
        );
        let catalog = fetch_openrouter_catalog("sk-or-1", Some(&url)).unwrap();
        assert_eq!(catalog.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["vendor/big", "vendor/odd", "vendor/small:free"]);
        let big = &catalog[0];
        assert!((big.in_cents_per_1k - 0.3).abs() < 1e-9, "{big:?}");
        assert!((big.out_cents_per_1k - 1.5).abs() < 1e-9, "{big:?}");
        assert_eq!((catalog[2].in_cents_per_1k, catalog[2].out_cents_per_1k), (0.0, 0.0));
        assert_eq!((catalog[1].in_cents_per_1k, catalog[1].out_cents_per_1k), (0.0, 0.0), "a missing price reads as unknown, not an error");
        let head = rx.recv().unwrap();
        assert!(head.starts_with("GET /api/v1/models "), "{head}");
        assert!(head.contains("Authorization: Bearer sk-or-1"), "{head}");

        let (url, _rx) = serve(200, r#"{"data":[{"id":"b","pricing":{}},{"id":"a","pricing":{}}]}"#);
        assert_eq!(fetch_models(HostedProvider::OpenRouter, "k", Some(&url)).unwrap(), ["a", "b"]);
        assert!(parse_openrouter_catalog(&serde_json::json!({"data":[{"pricing":{}}]})).is_err());
    }

    #[test]
    fn validate_key_maps_refused_unreachable_valid_and_other() {
        let (url, _rx) = serve(401, r#"{"error":"bad key"}"#);
        assert_eq!(
            validate_key(HostedProvider::Anthropic, "bad", Some(&url)),
            KeyCheck::Refused { message: "Anthropic refused this key. Check it on Anthropic's key page.".into() }
        );
        let (url, _rx) = serve(403, "{}");
        assert!(matches!(validate_key(HostedProvider::OpenAi, "bad", Some(&url)), KeyCheck::Refused { .. }));

        assert_eq!(
            validate_key(HostedProvider::Google, "k", Some("http://127.0.0.1:1")),
            KeyCheck::Unreachable { message: "Couldn't reach Google. The key is saved; models will load when you're online.".into() }
        );

        let (url, _rx) = serve(200, r#"{"data":[{"id":"claude-b"},{"id":"claude-a"}]}"#);
        assert_eq!(
            validate_key(HostedProvider::Anthropic, "sk-ant-1", Some(&url)),
            KeyCheck::Valid { models: vec!["claude-a".into(), "claude-b".into()], prices: vec![] }
        );

        let (url, _rx) = serve(200, r#"{"data":[{"id":"vendor/m","pricing":{"prompt":"0.000001","completion":"0.000002"}}]}"#);
        match validate_key(HostedProvider::OpenRouter, "sk-or-1", Some(&url)) {
            KeyCheck::Valid { models, prices } => {
                assert_eq!(models, ["vendor/m"]);
                assert_eq!(prices[0].id, "vendor/m");
                assert!((prices[0].in_cents_per_1k - 0.1).abs() < 1e-9);
            }
            other => panic!("{other:?}"),
        }

        let (url, _rx) = serve(500, "{}");
        assert!(matches!(validate_key(HostedProvider::OpenAi, "k", Some(&url)), KeyCheck::Other { .. }));
        let (url, _rx) = serve(200, "not json");
        assert!(matches!(validate_key(HostedProvider::OpenAi, "k", Some(&url)), KeyCheck::Other { .. }));

        let json = serde_json::to_value(KeyCheck::Refused { message: "m".into() }).unwrap();
        assert_eq!(json, serde_json::json!({"status": "refused", "message": "m"}));
        let json = serde_json::to_value(KeyCheck::Valid { models: vec!["a".into()], prices: vec![] }).unwrap();
        assert_eq!(json, serde_json::json!({"status": "valid", "models": ["a"]}));
    }

    #[test]
    fn key_check_refused_has_code() {
        let refused = KeyCheck::Refused { message: "m".into() };
        assert_eq!(refused.user_code(HostedProvider::Anthropic), Some(("key_refused", serde_json::json!({"provider": "Anthropic"}))));
        let offline = KeyCheck::Unreachable { message: "m".into() };
        assert_eq!(offline.user_code(HostedProvider::Google), Some(("key_unreachable", serde_json::json!({"provider": "Google"}))));
        assert_eq!(KeyCheck::Other { message: "m".into() }.user_code(HostedProvider::OpenAi), None);
        assert_eq!(KeyCheck::Valid { models: vec![], prices: vec![] }.user_code(HostedProvider::OpenAi), None);
    }

    #[test]
    fn key_check_message_in_spanish_differs_and_english_is_unchanged() {
        let refused = KeyCheck::Refused { message: "m".into() };
        let english = refused.user_message_in(HostedProvider::Anthropic, "").unwrap();
        assert_eq!(english, crate::l10n::text("", crate::l10n::keys::KEY_REFUSED, &[("provider", "Anthropic")]));
        assert_eq!(english, "Anthropic refused this key. Check it on Anthropic's key page.");
        let spanish = refused.user_message_in(HostedProvider::Anthropic, "es-US").unwrap();
        assert_ne!(spanish, english);
        assert!(spanish.contains("Anthropic"), "{spanish}");
        let offline = KeyCheck::Unreachable { message: "m".into() };
        assert_ne!(offline.user_message_in(HostedProvider::Google, "es").unwrap(), offline.user_message_in(HostedProvider::Google, "").unwrap());
        assert_eq!(KeyCheck::Other { message: "m".into() }.user_message_in(HostedProvider::OpenAi, "es"), None);
    }

    #[test]
    fn non_2xx_status_is_a_display_ready_error() {
        let (url, _rx) = serve(401, r#"{"error":"bad key"}"#);
        assert_eq!(
            fetch_models(HostedProvider::Anthropic, "bad", Some(&url)).unwrap_err(),
            "Anthropic model list request failed (status 401)."
        );
    }

    #[test]
    fn unreachable_server_is_a_display_ready_error() {
        let err = fetch_models(HostedProvider::Ollama, "", Some("http://127.0.0.1:1")).unwrap_err();
        assert_eq!(err, "Ollama model list request failed (status -1).");
    }

    #[test]
    fn malformed_body_is_an_error() {
        let (url, _rx) = serve(200, r#"{"unexpected":true}"#);
        assert!(fetch_models(HostedProvider::OpenAi, "k", Some(&url)).unwrap_err().contains("unexpected shape"));
        assert!(parse_models(HostedProvider::Anthropic, &serde_json::json!({"data":[{"nope":1}]})).is_err());
    }

    #[test]
    fn provider_names_parse() {
        assert_eq!(HostedProvider::parse("openai"), Some(HostedProvider::OpenAi));
        assert_eq!(HostedProvider::parse("OpenAI"), None);
    }
}
