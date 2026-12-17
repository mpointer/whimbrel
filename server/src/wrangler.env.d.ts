import type { KVNamespace, R2Bucket } from "@cloudflare/workers-types";

declare global {
  namespace Cloudflare {
    interface Env {
      ENROLLMENT_HANDOFF: KVNamespace;
      BACKUPS: R2Bucket;
      // MCP relay (src/mcpRelay.ts). Set on the Worker, never in wrangler.jsonc.
      // MCP_RELAY_DOMAIN: plain var, the domain the labels live under. Must be exactly "mcp.whimbrelapp.com", the domain
      //   the app has built in (core/mcp-relay-client/src/tls.rs); any other value makes every relay route answer 503.
      //   Not the relay's control host (relay.whimbrelapp.com).
      // MCP_RELAY_EMAILS: plain var, the comma-separated emails that may use the relay. Unset or empty: nobody may, and
      //   every relay route answers 403 relay_not_enabled.
      // MCP_RELAY_TICKET_SIGNING_KEY: secret, BASE64 of the raw 32-byte Ed25519 seed (standard base64, with padding),
      //   e.g. `openssl rand -base64 32`. The relay holds the matching public key. It is imported as PKCS#8 for WebCrypto.
      // CLOUDFLARE_DNS_TOKEN: secret, an API token limited to DNS edit on the one zone.
      // CLOUDFLARE_ZONE_ID: the zone that holds MCP_RELAY_DOMAIN.
    }
  }
}

export {};
