// Whether the person's own server, on their network, is the choice and counts as local. A line may then not say "this PC".
import { useEffect, useState } from "react";
import { customServerOnNetwork } from "./api";

/** Which computer answers, as far as this screen knows: "pc" keeps today's lines, "network" names the person's server, and
 *  "unknown" (not read yet, the read failed, or the answer's server is not named) claims neither. */
export type Place = "pc" | "network" | "unknown";

/** Where an answer from `provider` is made. Only the person's own server can be on the network. */
export function placeOf(provider: string | null | undefined, onNetwork: boolean | null): Place {
  if (provider === "custom_local") return onNetwork === null ? "unknown" : onNetwork ? "network" : "pc";
  // No provider named: it could be the server if the server is on the network.
  if (!provider) return onNetwork === false ? "pc" : "unknown";
  return "pc";
}

/** Read again when `key` changes. Null until read. */
export function useOnNetwork(key?: unknown): boolean | null {
  const [onNetwork, setOnNetwork] = useState<boolean | null>(null);
  useEffect(() => {
    let current = true;
    Promise.resolve(customServerOnNetwork()).then(
      (v) => current && typeof v === "boolean" && setOnNetwork(v),
      () => current && setOnNetwork(null),
    );
    return () => {
      current = false;
    };
  }, [key]);
  return onNetwork;
}
