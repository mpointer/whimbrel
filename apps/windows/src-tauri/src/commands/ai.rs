//! Settings → AI & Routing (plan Task 7): provider choice, default models, API keys
//! in Credential Manager, spend caps, local-only mode, per-surface prompts, and
//! today's spend.

use schemars::JsonSchema;
use serde::Serialize;
use tauri::State;

use crate::error::CommandError;
use crate::secrets::{accounts, SecretStore, APP_SERVICE};
use crate::settings::{keys, PromptSurface, Provider, RoutingSettings};
use crate::l10n::tr;
use crate::state::AppState;

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderKey {
    pub provider: Provider,
    /// The key with all but its last four characters hidden; `None` when unset.
    pub masked: Option<String>,
    /// Whether this key syncs to the account's other devices (off unless turned on).
    pub sync_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromptText {
    pub surface: PromptSurface,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpendView {
    pub user_cents: i64,
    pub global_cents: i64,
}

/// One row of the key on-ramp table (core/api::providers): where to get a key, its data
/// policy, what a key looks like, and the dated data-terms note where a free tier may
/// use prompts.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfoView {
    pub id: Provider,
    pub name: String,
    pub key_page_url: Option<String>,
    pub policy_url: Option<String>,
    pub key_prefix: Option<String>,
    pub data_terms: Option<DataTermsView>,
    /// The light-tier model; empty where the user picks it (OpenRouter) or there is none.
    pub cheap_model: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataTermsView {
    pub text: String,
    /// ISO date the policy page was last read.
    pub checked: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum KeyCheckStatus {
    Valid,
    /// 401 or 403: the provider rejected the key.
    Refused,
    /// No answer at all. The key is still saved; models load when online.
    Unreachable,
    Other,
}

/// What saving a key found out (core/api::hosted_models::validate_key).
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KeyCheckView {
    pub status: KeyCheckStatus,
    /// The one line the key row shows.
    pub message: String,
    pub models: Vec<String>,
}

/// Spend in cents for the Model usage section (core/api::usage::totals), UTC days.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageView {
    pub today_cents: i64,
    pub last_30_days_cents: i64,
    pub month_to_date_cents: i64,
    pub by_provider: Vec<ProviderSpendView>,
    /// This UTC month's spend per provider, including the user's other computers (budgets).
    pub month_by_provider: Vec<ProviderSpendView>,
}

/// A paid provider's monthly budget (Settings → AI); `None` is no budget.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderBudgetView {
    pub provider: Provider,
    pub cents: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSpendView {
    pub provider: String,
    pub cents: i64,
}

/// One call as the Model usage list shows it (core/api::usage::UsageRow).
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageRowView {
    pub ts_unix_ms: i64,
    pub task: String,
    pub provider: String,
    pub model: String,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub estimated_cost_cents: i64,
    /// A local call is not metered; the list says "local", never a zero.
    pub local: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AiSettings {
    pub routing: RoutingSettings,
    pub keys: Vec<ProviderKey>,
    /// Extra instructions for every summary (`summary.customPromptInstructions`).
    pub summary_instructions: String,
    pub prompts: Vec<PromptText>,
    pub spend: Option<SpendView>,
    pub providers: Vec<ProviderInfoView>,
    pub usage: Option<UsageView>,
    /// Each paid provider's monthly budget.
    pub budgets: Vec<ProviderBudgetView>,
    /// The Brave Search key the skin maker finds images with, masked; `None` when unset.
    pub image_search_key: Option<String>,
    /// The key of the user's own server, masked; `None` when unset.
    pub custom_server_key: Option<String>,
    /// The Ollama model the user chose isn't installed: what stands in meanwhile (Mac #581).
    pub ollama_warning: Option<OllamaWarning>,
    /// Hosted providers whose chosen model they said they don't have, with the default that
    /// answers meanwhile (`api::model_defaults`). The choice itself is kept.
    pub model_warnings: Vec<ModelWarning>,
}

/// Where the user's own server is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ServerPlace {
    ThisComputer,
    /// A private network address or a Tailscale one.
    PrivateNetwork,
    Public,
}

/// Why the user's own server can't be used, or its models can't be listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ServerProblem {
    /// Not an address of a server.
    Invalid,
    /// A user name or password in the address.
    HasCredentials,
    /// A public address without https.
    NeedsHttps,
    /// The name wasn't found, or it moved from a private address to a public one.
    NotFound,
    BecamePublic,
    /// The server rejected the key, or wants one.
    Refused,
    Unreachable,
    /// It answered, but not with a model list. Some servers have none.
    NoModelList,
}

/// What the user's own server said (core/api::hosted_models::check_custom_server).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerCheckView {
    pub place: Option<ServerPlace>,
    pub models: Vec<String>,
    pub problem: Option<ServerProblem>,
}

fn server_check_view(check: api::hosted_models::CustomServerCheck) -> ServerCheckView {
    use llm::custom_server::HostScope;
    ServerCheckView {
        place: check.scope.map(|s| match s {
            HostScope::ThisComputer => ServerPlace::ThisComputer,
            HostScope::PrivateNetwork => ServerPlace::PrivateNetwork,
            HostScope::Public => ServerPlace::Public,
        }),
        models: check.models,
        problem: check.problem.map(|code| match code {
            "has_credentials" => ServerProblem::HasCredentials,
            "needs_https" => ServerProblem::NeedsHttps,
            "not_found" => ServerProblem::NotFound,
            "became_public" => ServerProblem::BecamePublic,
            "refused" => ServerProblem::Refused,
            "unreachable" => ServerProblem::Unreachable,
            "no_model_list" => ServerProblem::NoModelList,
            _ => ServerProblem::Invalid,
        }),
    }
}

/// "{model} isn't available to your {provider} key; using {using} for now."
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelWarning {
    pub provider: Provider,
    pub model: String,
    pub using: String,
}

/// The recorded unavailable models that still matter: the provider's model is still the one
/// that went missing. A record for a model the user has since moved off is dropped.
pub fn model_warnings(routing: &RoutingSettings, seen: Vec<api::model_defaults::ModelUnavailable>) -> Vec<ModelWarning> {
    seen.into_iter()
        .filter_map(|u| {
            let provider = Provider::HOSTED.into_iter().find(|p| p.as_str() == u.provider)?;
            (routing.model_for(provider) == u.model).then_some(ModelWarning { provider, model: u.model, using: u.using })
        })
        .collect()
}

/// "{model} isn't installed. Whimbrel is using {fallback} until you install it or choose another model."
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OllamaWarning {
    pub model: String,
    pub fallback: String,
}

/// The on-ramp table as the UI reads it, in core's order.
pub fn provider_infos() -> Vec<ProviderInfoView> {
    api::providers::PROVIDERS
        .iter()
        .filter_map(|p| {
            let id = match p.id {
                "ollama" => Provider::Ollama,
                "anthropic" => Provider::Anthropic,
                "openai" => Provider::Openai,
                "google" => Provider::Google,
                "openrouter" => Provider::Openrouter,
                "whimbrel" => Provider::Whimbrel,
                _ => return None,
            };
            Some(ProviderInfoView {
                id,
                name: p.name.to_string(),
                key_page_url: p.key_page_url.map(str::to_string),
                policy_url: p.policy_url.map(str::to_string),
                key_prefix: p.key_prefix.map(str::to_string),
                data_terms: p.data_terms.as_ref().map(|t| DataTermsView { text: t.text.to_string(), checked: t.checked.to_string() }),
                cheap_model: p.cheap_model.to_string(),
            })
        })
        .collect()
}

fn usage_view(totals: api::usage::UsageTotals) -> UsageView {
    UsageView {
        today_cents: totals.today_cents,
        last_30_days_cents: totals.last_30_days_cents,
        month_to_date_cents: totals.month_to_date_cents,
        by_provider: totals.last_30_days_by_provider.into_iter().map(|p| ProviderSpendView { provider: p.provider, cents: p.cents }).collect(),
        month_by_provider: totals.month_to_date_by_provider.into_iter().map(|p| ProviderSpendView { provider: p.provider, cents: p.cents }).collect(),
    }
}

fn budget_views(settings: &crate::settings::SettingsFile) -> Vec<ProviderBudgetView> {
    let budgets = settings.monthly_budgets();
    Provider::HOSTED
        .into_iter()
        .map(|provider| ProviderBudgetView { provider, cents: budgets.get(provider.as_str()).copied().filter(|c| *c > 0) })
        .collect()
}

/// Whole cents from a typed dollar amount: `None`, zero or less, or not a number is no budget.
pub fn budget_cents(dollars: Option<f64>) -> Option<i64> {
    dollars.filter(|d| d.is_finite() && *d > 0.0).map(|d| (d * 100.0).round() as i64).filter(|c| *c > 0)
}

/// Sets one paid provider's monthly budget in dollars (`None` removes it), synced like the daily
/// caps, then pushes every budget to core and looks for notices the new amount reaches at once.
#[tauri::command]
pub async fn set_provider_budget(app: tauri::AppHandle, state: State<'_, AppState>, provider: Provider, dollars: Option<f64>) -> Result<Vec<ProviderBudgetView>, CommandError> {
    let views = {
        let mut file = state.settings.lock().unwrap();
        // Ollama and the user's own server are free: they have no budget to set.
        if !matches!(provider, Provider::Ollama | Provider::Custom) {
            crate::syncing::settings::edit(&mut file, |f| f.set_monthly_budget(provider.as_str(), budget_cents(dollars)));
            file.save().map_err(|e| CommandError::invalid_input(tr("Could not save settings: {error}", &[("error", &e.to_string())])))?;
        }
        budget_views(&file)
    };
    if let Some(store) = state.store.clone() {
        let settings = state.settings.clone();
        let pushed = tauri::async_runtime::spawn_blocking(move || {
            crate::budget_alert::push(&store, &settings);
            crate::budget_alert::check(&store);
            crate::budget_alert::show_if_queued(&app);
        })
        .await;
        if let Err(e) = pushed {
            tracing::warn!(error = %e, "could not apply the new budget");
        }
    }
    Ok(views)
}

/// "Open AI settings" from a "budget spent" message in another window or view.
#[tauri::command]
pub fn open_ai_settings(app: tauri::AppHandle) {
    crate::budget_alert::open_ai_settings(&app);
}

fn key_check_view(check: api::hosted_models::KeyCheck, provider: Provider) -> (KeyCheckView, Vec<api::hosted_models::OpenRouterModel>) {
    use api::hosted_models::KeyCheck;
    // Core renders Refused and Unreachable in English; the same lines in the user's language.
    let localized = check.user_message_in(hosted(provider), &crate::l10n::ui_language());
    match check {
        KeyCheck::Valid { models, prices } => {
            let message = tr("Saved. {count} models available.", &[("count", &models.len().to_string())]);
            (KeyCheckView { status: KeyCheckStatus::Valid, message, models }, prices)
        }
        KeyCheck::Refused { message } => (KeyCheckView { status: KeyCheckStatus::Refused, message: localized.unwrap_or(message), models: vec![] }, vec![]),
        KeyCheck::Unreachable { message } => {
            (KeyCheckView { status: KeyCheckStatus::Unreachable, message: localized.unwrap_or(message), models: vec![] }, vec![])
        }
        KeyCheck::Other { message } => (KeyCheckView { status: KeyCheckStatus::Other, message, models: vec![] }, vec![]),
    }
}

/// Shows only the last four characters, so a pasted key can be recognized but not read.
pub fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 8 {
        return "••••••••".to_string();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("••••••••{tail}")
}

fn key_account(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Anthropic => Some(accounts::ANTHROPIC_API_KEY),
        Provider::Openai => Some(accounts::OPENAI_API_KEY),
        Provider::Google => Some(accounts::GOOGLE_API_KEY),
        Provider::Openrouter => Some(accounts::OPENROUTER_API_KEY),
        // Whimbrel AI signs in with the sync account; it has no key. The user's own server has its
        // own commands: its key must never go to a hosted provider's check.
        Provider::Ollama | Provider::Whimbrel | Provider::Custom => None,
    }
}

fn hosted(provider: Provider) -> api::hosted_models::HostedProvider {
    use api::hosted_models::HostedProvider;
    match provider {
        Provider::Anthropic => HostedProvider::Anthropic,
        Provider::Openai => HostedProvider::OpenAi,
        Provider::Google => HostedProvider::Google,
        Provider::Openrouter => HostedProvider::OpenRouter,
        Provider::Ollama => HostedProvider::Ollama,
        // Never asked for a key check or a live list (`provider_models` answers from the priced
        // list first); Anthropic is what serves it.
        Provider::Whimbrel => HostedProvider::Anthropic,
        // Never asked either (`check_custom_server` is); this one takes no key and stays on this PC.
        Provider::Custom => HostedProvider::Ollama,
    }
}

/// Saves `key` for a hosted provider, or removes it when `None` or blank. The keys it returns
/// show sync off; `set_api_key` fills in the switches.
fn save_api_key(secrets: &dyn SecretStore, provider: Provider, key: Option<&str>) -> Result<Vec<ProviderKey>, CommandError> {
    let account = key_account(provider).ok_or_else(|| CommandError::invalid_input(tr("Ollama doesn't use an API key.", &[])))?;
    match key.map(str::trim).filter(|k| !k.is_empty()) {
        Some(k) => secrets.set_string(APP_SERVICE, account, k)?,
        None => secrets.delete(APP_SERVICE, account)?,
    }
    api_keys(secrets, &|_| false)
}

/// Each hosted provider's key, masked, with whether it syncs (`sync_on`).
fn api_keys(secrets: &dyn SecretStore, sync_on: &dyn Fn(Provider) -> bool) -> Result<Vec<ProviderKey>, CommandError> {
    Provider::HOSTED
        .into_iter()
        .map(|provider| {
            let stored = secrets.get_string(APP_SERVICE, key_account(provider).unwrap())?;
            Ok(ProviderKey { provider, masked: stored.as_deref().map(mask_key), sync_enabled: sync_on(provider) })
        })
        .collect()
}

/// Whether a provider's key sync switch is on in `file`.
fn key_sync_on(file: &crate::settings::SettingsFile) -> impl Fn(Provider) -> bool + '_ {
    move |provider| crate::syncing::settings::api_key_field(provider).is_some_and(|field| crate::syncing::settings::api_key_sync_enabled(file, field))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[tauri::command]
pub async fn ai_settings(state: State<'_, AppState>) -> Result<AiSettings, CommandError> {
    let (routing, summary_instructions, prompts, budgets, ollama_warning, synced) = {
        let settings = state.settings.lock().unwrap();
        let synced: Vec<Provider> = Provider::HOSTED.into_iter().filter(|p| key_sync_on(&settings)(*p)).collect();
        let prompts = PromptSurface::ALL.iter().map(|&surface| PromptText { surface, text: settings.prompt(surface) }).collect();
        let mut routing = settings.routing();
        let ollama_warning = crate::ollama_default::warning(&settings).map(|(model, fallback)| OllamaWarning { model, fallback });
        // The page shows the model the user chose, never the stand-in, so a save keeps their choice.
        if let Some(w) = &ollama_warning {
            routing.ollama_model = w.model.clone();
        }
        (routing, settings.get(keys::SUMMARY_CUSTOM_PROMPT).unwrap_or_default(), prompts, budget_views(&settings), ollama_warning, synced)
    };
    let (spend, usage, unavailable) = match &state.store {
        Some(store) => {
            let (today, totals, unavailable) = store
                .call(|s| (api::spend::spend_today(s, None, now_ms()), api::usage::totals(s, now_ms()), api::model_defaults::unavailable(s)))
                .await?;
            (Some(SpendView { user_cents: today.user_cents, global_cents: today.global_cents }), Some(usage_view(totals)), unavailable)
        }
        None => (None, None, Vec::new()),
    };
    let model_warnings = model_warnings(&routing, unavailable);
    let image_search_key = state.secrets.get_string(APP_SERVICE, accounts::IMAGE_SEARCH_API_KEY)?.as_deref().map(mask_key);
    let custom_server_key = state.secrets.get_string(APP_SERVICE, accounts::CUSTOM_SERVER_API_KEY)?.as_deref().map(mask_key);
    let keys = api_keys(&*state.secrets, &|p| synced.contains(&p))?;
    Ok(AiSettings { routing, keys, summary_instructions, prompts, spend, providers: provider_infos(), usage, budgets, image_search_key, custom_server_key, ollama_warning, model_warnings })
}

/// Checks the saved key for `provider` against its model list; for OpenRouter a valid
/// key also refreshes the cached prices core bills from.
#[tauri::command]
pub async fn key_check(state: State<'_, AppState>, provider: Provider) -> Result<KeyCheckView, CommandError> {
    let account = key_account(provider).ok_or_else(|| CommandError::invalid_input(tr("Ollama doesn't use an API key.", &[])))?;
    let key = state
        .secrets
        .get_string(APP_SERVICE, account)?
        .ok_or_else(|| CommandError::not_configured(tr("Add a {provider} API key first.", &[("provider", provider.as_str())])))?;
    let check = tokio::task::spawn_blocking(move || api::hosted_models::validate_key(hosted(provider), &key, None))
        .await
        .map_err(|e| CommandError::network(e.to_string()))?;
    let (view, prices) = key_check_view(check, provider);
    if provider == Provider::Openrouter && !prices.is_empty() {
        let mut settings = state.settings.lock().unwrap();
        settings.set_openrouter_prices(&prices.into_iter().map(|m| (m.id, (m.in_cents_per_1k, m.out_cents_per_1k))).collect());
        settings.save().map_err(|e| CommandError::invalid_input(tr("Could not save settings: {error}", &[("error", &e.to_string())])))?;
    }
    Ok(view)
}

/// The one-line warning when `key` does not look like `provider`'s key; `None` when it does.
#[tauri::command]
pub fn key_format_hint(provider: Provider, key: String) -> Option<String> {
    api::providers::format_hint(provider.as_str(), &key)
}

/// The phone app's beta sign-up, linked from Settings → Sync & Devices.
pub const MOBILE_BETA_URL: &str = "https://whimbrelapp.com/mobile-beta/";

/// The Whimbrel Discord, linked from Settings → About and the tray menu (the Mac's
/// Help → "Join the Whimbrel Discord…"). The same invite as the website's `discordUrl`.
pub const DISCORD_URL: &str = "https://discord.gg/fetZZA8Ax";

/// The plans page behind "See Plus" on the Backups card (the Mac's `plusURL`).
pub const PRICING_URL: &str = "https://whimbrelapp.com/pricing";

/// The pages the UI may open: every provider's key and policy page, the Ollama download,
/// the phone beta sign-up, the Discord invite and the plans page, plus a meeting's conference link. Anything else is refused,
/// so the UI cannot be made to open an arbitrary URL.
pub fn external_url_allowed(url: &str) -> bool {
    url == "https://ollama.com/download"
        || url == super::launch::RESTORE_HELP_URL
        || url == MOBILE_BETA_URL
        || url == DISCORD_URL
        || url == PRICING_URL
        || api::connectors::calendar::is_conference_link(url)
        || api::providers::PROVIDERS.iter().any(|p| p.key_page_url == Some(url) || p.policy_url == Some(url))
}

/// Opens one of the on-ramp's pages in the default browser.
#[tauri::command]
pub fn open_external(url: String) -> Result<(), CommandError> {
    if !external_url_allowed(&url) {
        return Err(CommandError::invalid_input(tr("That page is not one Whimbrel opens.", &[])));
    }
    crate::syncing::controller::open_in_browser(&url).map_err(CommandError::invalid_input)
}

/// The newest calls of the last `days` days (at most 200), newest first.
#[tauri::command]
pub async fn usage_rows(state: State<'_, AppState>, days: Option<i64>) -> Result<Vec<UsageRowView>, CommandError> {
    let now = now_ms();
    let since = now - days.unwrap_or(7).clamp(1, 90) * 24 * 60 * 60 * 1000;
    let rows = state.store()?.call(move |s| api::usage::list(s, since, now + 1, 200)).await?;
    Ok(rows
        .into_iter()
        .map(|r| UsageRowView {
            ts_unix_ms: r.ts_unix_ms,
            task: r.task,
            provider: r.provider,
            model: r.model,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            estimated_cost_cents: r.estimated_cost_cents,
            local: r.local,
        })
        .collect())
}

/// Blank text removes the key (no extra summary instructions).
#[tauri::command]
pub fn set_summary_instructions(state: State<'_, AppState>, text: String) -> Result<(), CommandError> {
    let mut settings = state.settings.lock().unwrap();
    let text = text.trim();
    crate::syncing::settings::edit(&mut settings, |f| f.set(keys::SUMMARY_CUSTOM_PROMPT, (!text.is_empty()).then_some(text)));
    settings.save().map_err(|e| CommandError::invalid_input(tr("Could not save settings: {error}", &[("error", &e.to_string())])))
}

/// Saves or (with `None` / blank) removes a hosted provider's key.
#[tauri::command]
pub fn set_api_key(state: State<'_, AppState>, provider: Provider, key: Option<String>) -> Result<Vec<ProviderKey>, CommandError> {
    let mut settings = state.settings.lock().unwrap();
    save_api_key(&*state.secrets, provider, key.as_deref())?;
    let keys = api_keys(&*state.secrets, &key_sync_on(&settings))?;
    // Stamped on every save and clear, so this edit beats the account's older copy once the key
    // syncs (core's "bumped by save/clear of the key"). Only the stamp goes in the settings file.
    if let Some(field) = crate::syncing::settings::api_key_field(provider) {
        settings.set_stamp(field, crate::syncing::settings::now_ms());
        settings.save().map_err(|e| CommandError::invalid_input(tr("Could not save settings: {error}", &[("error", &e.to_string())])))?;
    }
    Ok(keys)
}

/// Turns a hosted provider's key sync on or off on this PC. Off by default; turning it off sends
/// the account a delete dated by the switch, which never removes a key saved after it.
#[tauri::command]
pub fn set_api_key_sync(state: State<'_, AppState>, provider: Provider, enabled: bool) -> Result<Vec<ProviderKey>, CommandError> {
    let field = crate::syncing::settings::api_key_field(provider).ok_or_else(|| CommandError::invalid_input(tr("Ollama doesn't use an API key.", &[])))?;
    let mut settings = state.settings.lock().unwrap();
    crate::syncing::settings::edit(&mut settings, |f| f.set(&crate::syncing::settings::api_key_switch(field), Some(enabled)));
    settings.save().map_err(|e| CommandError::invalid_input(tr("Could not save settings: {error}", &[("error", &e.to_string())])))?;
    let keys = api_keys(&*state.secrets, &key_sync_on(&settings));
    keys
}

/// Saves or (with `None` / blank) removes the image search key; returns it masked. It stays on this
/// device and never syncs.
#[tauri::command]
pub fn set_image_search_key(state: State<'_, AppState>, key: Option<String>) -> Result<Option<String>, CommandError> {
    save_local_key(&*state.secrets, accounts::IMAGE_SEARCH_API_KEY, key.as_deref())
}

/// Saves or (with `None` / blank) removes the key of the user's own server; returns it masked. It
/// stays on this device and never syncs, like the server's address.
#[tauri::command]
pub fn set_custom_server_key(state: State<'_, AppState>, key: Option<String>) -> Result<Option<String>, CommandError> {
    save_local_key(&*state.secrets, accounts::CUSTOM_SERVER_API_KEY, key.as_deref())
}


/// Whether the user's own server is the choice, counts as local, and is another computer: what a screen
/// must not call "on this PC". Looks a name up.
#[tauri::command]
pub async fn custom_server_on_network(state: State<'_, AppState>) -> Result<bool, CommandError> {
    let routing = state.settings.lock().unwrap().routing();
    if routing.preferred_provider != crate::settings::Provider::Custom {
        return Ok(false);
    }
    tokio::task::spawn_blocking(move || {
        llm::set_lan_server_is_local(routing.lan_server_is_local);
        llm::CustomServer::parse(&routing.custom_base_url).is_ok_and(|s| {
            !s.is_this_computer() && s.provider_for(routing.custom_model.trim()) == llm::Provider::CustomLocal
        })
    })
    .await
    .map_err(|e| CommandError::network(e.to_string()))
}

/// Asks the saved server for its models, with the saved key. The address is read here, never taken
/// from the page: the key goes only where the settings say.
#[tauri::command]
pub async fn custom_server_check(state: State<'_, AppState>) -> Result<ServerCheckView, CommandError> {
    let address = state.settings.lock().unwrap().routing().custom_base_url;
    let key = state.secrets.get_string(APP_SERVICE, accounts::CUSTOM_SERVER_API_KEY)?;
    let check = tokio::task::spawn_blocking(move || api::hosted_models::check_custom_server(&address, key.as_deref()))
        .await
        .map_err(|e| CommandError::network(e.to_string()))?;
    Ok(server_check_view(check))
}

fn save_local_key(secrets: &dyn SecretStore, account: &str, key: Option<&str>) -> Result<Option<String>, CommandError> {
    match key.map(str::trim).filter(|k| !k.is_empty()) {
        Some(k) => secrets.set_string(APP_SERVICE, account, k)?,
        None => secrets.delete(APP_SERVICE, account)?,
    }
    Ok(secrets.get_string(APP_SERVICE, account)?.as_deref().map(mask_key))
}

#[tauri::command]
pub fn set_prompt(state: State<'_, AppState>, surface: PromptSurface, text: String) -> Result<(), CommandError> {
    let mut settings = state.settings.lock().unwrap();
    crate::syncing::settings::edit(&mut settings, |f| f.set_prompt(surface, &text));
    settings.save().map_err(|e| CommandError::invalid_input(tr("Could not save settings: {error}", &[("error", &e.to_string())])))
}

/// The provider's model list (a network call; Ollama is asked on localhost).
#[tauri::command]
pub async fn provider_models(state: State<'_, AppState>, provider: Provider) -> Result<Vec<String>, CommandError> {
    // Whimbrel AI: its server's list (every id priced), or the built-in one when that can't be
    // read: offline, signed out of sync, or a server that predates the route.
    if provider == Provider::Whimbrel {
        let Some(sync) = state.sync.clone() else { return Ok(crate::whimbrel_ai::offered()) };
        let reading = sync.clone();
        let read = tokio::task::spawn_blocking(move || reading.refresh_ai_models()).await;
        if let Ok(Err(e)) = read {
            tracing::info!(error = %e, "Whimbrel AI's model list wasn't read; the built-in list stands");
        }
        return Ok(sync.whimbrel_models());
    }
    if provider == Provider::Custom {
        let check = custom_server_check(state).await?;
        return match check.problem {
            None => Ok(check.models),
            Some(_) => Err(CommandError::not_configured(tr("Your custom server didn't send a list of models. Check it in Settings → AI → Providers, or type the model's name.", &[]))),
        };
    }
    let key = match key_account(provider) {
        Some(account) => state
            .secrets
            .get_string(APP_SERVICE, account)?
            .ok_or_else(|| CommandError::not_configured(tr("Add a {provider} API key first.", &[("provider", provider.as_str())])))?,
        None => String::new(),
    };
    let models = tokio::task::spawn_blocking(move || api::hosted_models::fetch_models(hosted(provider), &key, None))
        .await
        .map_err(|e| CommandError::network(e.to_string()))?
        .map_err(CommandError::network)?;
    // Ollama's list also decides which installed model stands in for a missing default.
    if provider == Provider::Ollama {
        crate::ollama_default::update(&state.settings.lock().unwrap(), &models);
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_budget_becomes_whole_cents_and_nothing_or_zero_is_none() {
        assert_eq!(budget_cents(Some(25.0)), Some(2500));
        assert_eq!(budget_cents(Some(12.345)), Some(1235));
        assert_eq!(budget_cents(Some(0.001)), None, "rounds to zero: no budget");
        assert_eq!(budget_cents(Some(0.0)), None);
        assert_eq!(budget_cents(Some(-5.0)), None);
        assert_eq!(budget_cents(Some(f64::NAN)), None);
        assert_eq!(budget_cents(None), None);
    }

    #[test]
    fn keys_are_masked_to_their_last_four_characters() {
        assert_eq!(mask_key("sk-ant-api03-abcdefgh1234"), "••••••••1234");
        assert_eq!(mask_key("short"), "••••••••", "short keys reveal nothing");
        assert!(!mask_key("sk-ant-api03-secretpart-1234").contains("secretpart"));
    }

    #[test]
    fn a_saved_key_reads_back_masked_and_blank_removes_it() {
        let secrets = crate::secrets::MemorySecrets::default();
        let keys = save_api_key(&secrets, Provider::Anthropic, Some("  sk-ant-api03-secretpart-9876 \n")).unwrap();
        let anthropic = keys.iter().find(|k| k.provider == Provider::Anthropic).unwrap();
        assert_eq!(anthropic.masked.as_deref(), Some("••••••••9876"));
        assert!(keys.iter().filter(|k| k.provider != Provider::Anthropic).all(|k| k.masked.is_none()));
        // Stored trimmed, under the Mac's account name, where RoutingConfig reads it.
        assert_eq!(secrets.get_string(APP_SERVICE, "anthropic-api-key").unwrap().as_deref(), Some("sk-ant-api03-secretpart-9876"));

        let keys = save_api_key(&secrets, Provider::Anthropic, Some("   ")).unwrap();
        assert!(keys.iter().all(|k| k.masked.is_none()));
        assert_eq!(secrets.get(APP_SERVICE, "anthropic-api-key").unwrap(), None);
        assert!(save_api_key(&secrets, Provider::Ollama, Some("x")).is_err(), "Ollama has no key");
    }

    #[test]
    fn the_image_search_key_saves_under_the_macs_account() {
        let secrets = crate::secrets::MemorySecrets::default();
        assert_eq!(save_local_key(&secrets, accounts::IMAGE_SEARCH_API_KEY, Some(" BSA-brave-key-1234 ")).unwrap().as_deref(), Some("••••••••1234"));
        assert_eq!(secrets.get_string(APP_SERVICE, "image-search-api-key").unwrap().as_deref(), Some("BSA-brave-key-1234"));
        assert_eq!(save_local_key(&secrets, accounts::IMAGE_SEARCH_API_KEY, None).unwrap(), None);
        assert_eq!(secrets.get(APP_SERVICE, "image-search-api-key").unwrap(), None);
    }

    /// `cargo test --lib -- --ignored saved_keys_load_model_lists`. Fetches each hosted
    /// provider's model list with the key saved in the real Credential Manager, the way
    /// Settings → Load models does. Prints only a count or the display-ready error,
    /// never a key.
    #[test]
    #[ignore = "reads the real Credential Manager and calls hosted provider APIs"]
    fn saved_keys_load_model_lists() {
        let secrets = crate::secrets::CredentialManager;
        for provider in [Provider::Anthropic, Provider::Openai, Provider::Google] {
            let Some(key) = secrets.get_string(APP_SERVICE, key_account(provider).unwrap()).unwrap() else {
                println!("{}: no key saved", provider.as_str());
                continue;
            };
            let shape = format!("{} chars, trimmed={}", key.chars().count(), key.trim() == key);
            match api::hosted_models::fetch_models(hosted(provider), &key, None) {
                Ok(models) => println!("{} ({shape}): {} models, first {:?}", provider.as_str(), models.len(), models.iter().take(3).collect::<Vec<_>>()),
                Err(e) => println!("{} ({shape}): {e}", provider.as_str()),
            }
        }
    }

    #[test]
    fn every_hosted_provider_has_the_macs_keychain_account() {
        assert_eq!(key_account(Provider::Anthropic), Some("anthropic-api-key"));
        assert_eq!(key_account(Provider::Openai), Some("openai-api-key"));
        assert_eq!(key_account(Provider::Google), Some("google-api-key"));
        assert_eq!(key_account(Provider::Openrouter), Some("openrouter-api-key"));
        assert_eq!(key_account(Provider::Ollama), None);
        let secrets = crate::secrets::MemorySecrets::default();
        assert_eq!(api_keys(&secrets, &|_| false).unwrap().iter().map(|k| k.provider).collect::<Vec<_>>(), Provider::HOSTED.to_vec());
    }

    #[test]
    fn the_provider_table_reaches_the_ui_with_every_core_row() {
        let infos = provider_infos();
        assert_eq!(infos.len(), api::providers::PROVIDERS.len(), "a core row with an id this enum lacks would be dropped silently");
        let whimbrel = infos.iter().find(|p| p.id == Provider::Whimbrel).unwrap();
        assert_eq!((whimbrel.name.as_str(), whimbrel.key_page_url.as_deref()), ("Whimbrel AI", None));
        assert!(whimbrel.data_terms.as_ref().unwrap().text.starts_with("Your request goes through Whimbrel's server to Anthropic."));
        let google = infos.iter().find(|p| p.id == Provider::Google).unwrap();
        assert!(google.key_page_url.as_deref().unwrap().starts_with("https://"));
        assert_eq!(google.data_terms.as_ref().unwrap().checked.len(), 10);
        assert_eq!(google.cheap_model, api::model_defaults::cached().model(llm::Provider::Google), "core's current default");
        assert_eq!(infos.iter().find(|p| p.id == Provider::Ollama).unwrap().key_page_url, None);
    }

    #[test]
    fn a_missing_chosen_model_warns_until_the_user_moves_off_it() {
        let routing = RoutingSettings { google_model: "gemini-2.5-pro".into(), ..RoutingSettings::default() };
        let seen = |provider: &str, model: &str| api::model_defaults::ModelUnavailable {
            provider: provider.into(),
            model: model.into(),
            using: "stand-in".into(),
            since_ms: 1,
        };
        assert_eq!(
            model_warnings(&routing, vec![seen("google", "gemini-2.5-pro"), seen("openai", "gpt-gone"), seen("venice", "x")]),
            [ModelWarning { provider: Provider::Google, model: "gemini-2.5-pro".into(), using: "stand-in".into() }],
            "OpenAI is set to another model now, and an unknown provider is ignored"
        );
    }

    #[test]
    fn key_checks_map_to_their_status_and_line() {
        use api::hosted_models::{KeyCheck, OpenRouterModel};
        let (view, prices) = key_check_view(KeyCheck::Valid { models: vec!["a".into()], prices: vec![] }, Provider::Openai);
        assert_eq!((view.status, view.message.as_str(), prices.len()), (KeyCheckStatus::Valid, "Saved. 1 model available.", 0));
        let (view, prices) = key_check_view(KeyCheck::Valid {
            models: vec!["v/m".into(), "v/n".into()],
            prices: vec![OpenRouterModel { id: "v/m".into(), in_cents_per_1k: 0.1, out_cents_per_1k: 0.5 }],
        }, Provider::Openrouter);
        assert_eq!(view.message, "Saved. 2 models available.");
        assert_eq!(prices[0].id, "v/m");
        // Core's line in the shell's language (English in tests), not the variant's text.
        let (view, _) = key_check_view(KeyCheck::Refused { message: "no".into() }, Provider::Anthropic);
        assert_eq!((view.status, view.message.as_str()), (KeyCheckStatus::Refused, "Anthropic refused this key. Check it on Anthropic's key page."));
        let (view, _) = key_check_view(KeyCheck::Unreachable { message: "offline".into() }, Provider::Google);
        assert_eq!(view.status, KeyCheckStatus::Unreachable);
        assert_eq!(key_format_hint(Provider::Google, "sk-abc".into()).unwrap(), "This doesn't look like a Google Gemini key. Keys from Google Gemini start with \"AIza\".");
        assert_eq!(key_format_hint(Provider::Google, "AIza-abc".into()), None);
    }

    #[test]
    fn only_the_on_ramps_own_pages_may_be_opened() {
        assert!(external_url_allowed("https://ollama.com/download"));
        assert!(external_url_allowed("https://aistudio.google.com/apikey"));
        assert!(external_url_allowed("https://openrouter.ai/privacy"));
        assert!(external_url_allowed("https://whimbrelapp.com/mobile-beta/"));
        assert!(!external_url_allowed("https://whimbrelapp.com/mobile-beta/?x=1"));
        // Every page the UI holds as a constant must open: "See Plus" shipped without being listed.
        for source in [
            include_str!("../../../ui/src/settings/AboutCard.tsx"),
            include_str!("../../../ui/src/settings/LibraryMissingBanner.tsx"),
            include_str!("../../../ui/src/settings/redesign/sections/devices/BackupsCard.tsx"),
            include_str!("../../../ui/src/settings/redesign/sections/devices/PhoneCard.tsx"),
        ] {
            let urls: Vec<&str> = source.lines().filter_map(|l| l.split_once("_URL = \"")?.1.split('"').next()).collect();
            assert!(!urls.is_empty());
            for url in urls {
                assert!(external_url_allowed(url), "the UI opens {url}, which is not on the list");
            }
        }
        assert!(external_url_allowed("https://discord.gg/fetZZA8Ax"));
        assert!(!external_url_allowed("https://discord.gg/other"));
        assert!(!external_url_allowed("https://example.com"));
        assert!(!external_url_allowed("http://ollama.com/download"));
        assert!(!external_url_allowed("file:///C:/Windows"));
        assert!(external_url_allowed("https://meet.google.com/abc-defg-hij"));
        assert!(!external_url_allowed("https://example.com/?next=https://meet.google.com/abc"));
    }
}
