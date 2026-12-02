/**
 * Where a tool call's Google access token comes from.
 *
 * Whimbrel on Windows runs one process for every connected account and sends each call's token in
 * the request's `_meta` under {@link TOKEN_META_KEY}. Anything else that runs this server (the Mac,
 * Claude Desktop) sets one account's token in the environment at start. The per-call token wins.
 * The token is never logged, and never part of a tool's arguments or an error message.
 */
export const TOKEN_META_KEY = "whimbrel/accessToken";

/** Advertised in the server's capabilities, so a client knows it may send a token per call. */
export const PER_CALL_TOKEN_CAPABILITY = "whimbrel/perCallToken";

export function accessToken(meta: Record<string, unknown> | undefined, envName: string, env: NodeJS.ProcessEnv = process.env): string {
  const perCall = meta?.[TOKEN_META_KEY];
  if (typeof perCall === "string" && perCall.length > 0) {
    return perCall;
  }
  const fromEnv = env[envName];
  if (!fromEnv) {
    throw new Error(`${envName} is not set`);
  }
  return fromEnv;
}
