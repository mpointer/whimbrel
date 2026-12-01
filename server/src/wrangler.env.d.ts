import type { KVNamespace, R2Bucket } from "@cloudflare/workers-types";

declare global {
  namespace Cloudflare {
    interface Env {
      ENROLLMENT_HANDOFF: KVNamespace;
      BACKUPS: R2Bucket;
    }
  }
}

export {};
