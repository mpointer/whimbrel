import type { CommandError, ProviderFailureReason } from "./generated/types";
import { t } from "./l10n";
import { formatDollars, providers } from "./settings/aiModel";

/** A sentence for the user, in the UI language. The spend-cap wording follows the Mac's. The shell
 *  renders every other kind's `message` in the UI language itself (W5), so it is shown as is. */
export function describeError(err: CommandError): string {
  switch (err.kind) {
    case "spend_cap": {
      // Cents as strings, so "1487¢" doesn't gain a separator.
      const amounts = { spent: String(err.spent_cents), cap: String(err.cap_cents) };
      return err.scope === "user"
        ? t("You've reached today's spend cap ({spent}¢ of {cap}¢). It resets at midnight UTC, or raise it in Settings.", amounts)
        : t("Whimbrel's app-wide spend limit for today is reached ({spent}¢ of {cap}¢). Try again tomorrow.", amounts);
    }
    case "provider_failure":
      return (
        (err.reason && providerFailureReason(err.reason)) ??
        t("No model provider could answer. Check that Ollama is running or that a hosted provider has a key in Settings.")
      );
    case "budget_spent": {
      const known = providers().find((p) => p.id === err.provider);
      return t("Your {provider} budget for this month is spent ({spent} of {budget}). Raise it in Settings → AI.", {
        provider: known?.label ?? err.provider,
        spent: formatDollars(err.spent_cents),
        budget: formatDollars(err.budget_cents),
      });
    }
    default:
      return err.message;
  }
}

/** Why every provider failed, the Mac's sentences (core #575); `null` keeps the general line. */
export function providerFailureReason(reason: ProviderFailureReason): string | null {
  const name = (p: string) => providers().find((x) => x.id === (p === "custom_local" ? "custom" : p))?.label ?? p;
  const custom = "provider" in reason && (reason.provider === "custom" || reason.provider === "custom_local");
  switch (reason.kind) {
    case "ollama_model_missing":
      return t("Ollama doesn't have the model {model}. Pick one you have in Settings → AI, or run: ollama pull {model}", {
        model: reason.model,
      });
    case "ollama_not_running":
      return t("Ollama isn't running on this computer. Start Ollama, or choose Whimbrel AI or add an API key in Settings → AI.");
    case "local_model_missing":
      return t("No local model is installed.");
    case "no_provider_configured":
      return t("No AI provider is set up. Add one in Settings → AI.");
    case "unauthorized":
      return t("{provider} rejected the API key. Check it in Settings → AI.", { provider: name(reason.provider) });
    case "rate_limited":
      return t("{provider} is busy or out of credit. Try again shortly.", { provider: name(reason.provider) });
    case "credit_exhausted":
      // A Plus account's message names the month's allowance too (the Mac's PlusCopy.creditExhaustedMessage).
      return reason.plus
        ? t("Your Whimbrel AI credit or monthly allowance is used up. Add credit in Settings, or choose another model in Settings → AI.")
        : t("Whimbrel AI credit is used up. Add credit in Settings.");
    case "model_unavailable":
      return t("{provider} doesn't offer the model {model} to your key. Choose another in Settings → AI.", {
        provider: name(reason.provider),
        model: reason.model,
      });
    // The exclusion gate held the request back: nothing was sent (the Mac's sentences, X6 Task 10).
    case "excluded_client":
      return t(
        "Not sent: only a local model on this PC may answer this (it involves a client excluded from hosted models, or Local-only mode is on), and none could. Set one up in Settings → AI.",
      );
    case "exclusion_unreadable":
      return t(
        "Not sent: Whimbrel couldn't read which clients are excluded from hosted models, so nothing goes to a hosted model until it can. Try again in a moment, or use a local model.",
      );
    // The Mac's sentence: the meeting may hold Google Calendar text this hosted provider may not receive.
    case "google_data_withheld":
      return t("Not sent to {provider}: this meeting may hold Google Calendar text, which it isn't allowed to receive.", {
        provider: name(reason.provider),
      });
    // Ollama stopped the answer at the model's context limit (the Mac's sentence, this app's Settings → AI).
    case "ollama_cut_off":
      return t("{model} ran out of room before it finished. Choose another model in Settings → AI.", { model: reason.model });
    // Ollama answered and then didn't finish (stalled or timed out): too much for a slower computer.
    case "network":
      if (custom) return t("Whimbrel couldn't reach your custom server. Check that it is running, and its address in Settings → AI.");
      return reason.provider === "ollama" ? localModelDidNotFinish() : null;
    case "other":
      return reason.provider === "ollama" && reason.status == null ? localModelDidNotFinish() : null;
    default:
      return null;
  }
}

const localModelDidNotFinish = (): string =>
  t("The local model (Ollama) didn't finish. Long meetings can be too much for it on a slower computer: choose Whimbrel AI or a smaller Ollama model in Settings → AI, then use Regenerate summary.");

/** Whether a rejected `invoke` carried a `CommandError` (vs. a Tauri-level failure). */
export function isCommandError(value: unknown): value is CommandError {
  return typeof value === "object" && value !== null && typeof (value as { kind?: unknown }).kind === "string";
}

/** Either exclusion refusal: the gate held the request back and nothing was sent. Only `excluded_client` is
 *  retried with local-only routing; `exclusion_unreadable` holds every hosted request until the setting reads
 *  again. */
export function isExclusionRefusal(err: CommandError): boolean {
  return err.kind === "provider_failure" && (err.reason?.kind === "excluded_client" || err.reason?.kind === "exclusion_unreadable");
}
