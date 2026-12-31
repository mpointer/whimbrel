// The user's own OpenAI-compatible server (issue 1480): what its address says, and what a check of it found. The shell and core
// decide where a request goes; this only words the screen, with core's rule for "on this PC" (llm::CustomServer).

import { isOllamaCloudModel } from "../conversations/model";
import type { RoutingSettings, ServerCheckView, ServerProblem } from "../generated/types";
import { t } from "../l10n";

type CustomRouting = Pick<RoutingSettings, "customBaseUrl" | "customModel">;

/** The host the address names, or null when it isn't an address. No scheme means http, as in core. */
export function hostOf(address: string): string | null {
  const a = address.trim();
  if (!a) return null;
  try {
    const url = new URL(a.includes("://") ? a : `http://${a}`);
    return (url.protocol === "http:" || url.protocol === "https:") && url.hostname ? url.hostname : null;
  } catch {
    return null;
  }
}

/** Whether the address itself says "this PC": localhost or a loopback address. A LAN name that resolves here doesn't count. */
export function addressIsThisPc(address: string): boolean {
  const host = hostOf(address)?.replace(/\.$/, "").toLowerCase();
  return !!host && (host === "localhost" || host.endsWith(".localhost") || host === "[::1]" || /^127(\.\d+){3}$/.test(host));
}

/** An address and a model: without both, requests go to Ollama. */
export const customSetUp = (r: CustomRouting): boolean => !!hostOf(r.customBaseUrl) && !!r.customModel.trim();

/** Set up, on this PC, and not one of Ollama's cloud models: what Local-only mode allows. */
export const customOnThisPc = (r: CustomRouting): boolean => customSetUp(r) && addressIsThisPc(r.customBaseUrl) && !isOllamaCloudModel(r.customModel);

/** The context window box: a whole number of tokens is a setting, empty or zero is none (`null`, the server's own figure
 *  then), and anything else is `undefined`, not stored. The Rust side keeps it in a u32. */
export function contextTokensFrom(text: string): number | null | undefined {
  const v = text.trim();
  if (v === "" || /^0+$/.test(v)) return null;
  if (!/^\d+$/.test(v)) return undefined;
  const n = Number(v);
  return n <= 4294967295 ? n : undefined;
}

/** http to another computer: nothing encrypts it on the way (Tailscale encrypts its own traffic). */
export const sendsUnencrypted = (address: string): boolean => !!hostOf(address) && !addressIsThisPc(address) && !/^https:/i.test(address.trim());

export function problemLine(problem: ServerProblem): string {
  switch (problem) {
    case "invalid":
      return t("That isn't a server address. Enter one like http://localhost:8080 or https://models.example.com.");
    case "hasCredentials":
      return t("Take the user name and password out of the address. If the server needs a key, save it below.");
    case "needsHttps":
      return t("A server on the public internet needs an address that starts with https://.");
    case "notFound":
      return t("Whimbrel couldn't find a server with that name.");
    case "becamePublic":
      return t("This name led to your own network a short while ago and now leads to a public address, so Whimbrel isn't sending anything to it. Check the address.");
    case "refused":
      return t("The server answered but refused the request. Check the key.");
    case "unreachable":
      return t("Whimbrel couldn't reach the server. Check that it is running and that the address and port are right.");
    case "noModelList":
      return t("The server answered but didn't send a list of models. Type the model's name yourself.");
  }
}

/** Where the server is and what it has: "On your private network or Tailscale. 3 models." */
export function checkLine(check: ServerCheckView): string {
  const parts: string[] = [];
  if (check.place === "thisComputer") parts.push(t("This server is on this PC."));
  if (check.place === "privateNetwork") parts.push(t("This server is on your private network or Tailscale."));
  if (check.place === "public") parts.push(t("This server is at a public address."));
  if (!check.problem) parts.push(t("Models found: {count}.", { count: check.models.length }));
  return parts.join(" ");
}
