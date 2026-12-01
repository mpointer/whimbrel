import type { KVNamespace } from "@cloudflare/workers-types";
import type { BackupBucket, BackupObject } from "../../src/backup";

/** KV in a Map. `get`, `put` and `delete` are all the backup code uses (TTLs are enforced by the
 * session's own `expires`, which tests move with an injected `now`). */
export class MemoryKV {
  map = new Map<string, string>();
  async get(key: string): Promise<string | null> {
    return this.map.get(key) ?? null;
  }
  async put(key: string, value: string): Promise<void> {
    this.map.set(key, value);
  }
  async delete(key: string): Promise<void> {
    this.map.delete(key);
  }
  asKv(): KVNamespace {
    return this as unknown as KVNamespace;
  }
}

/** An R2 bucket in a Map, with the surface `BackupBucket` names and a clock the test moves, so object
 * ages (the 48 hour rule) are exact. It records every delete call, to prove 1,000-key batches. */
export class MemoryBucket implements BackupBucket {
  objects = new Map<string, { bytes: Uint8Array; uploaded: number }>();
  deleteCalls: number[] = [];
  listCalls = 0;
  /** Runs after each `list` returns (a hook for "a commit landed while the listing ran"). */
  afterList: (() => Promise<void>) | null = null;
  constructor(public clock: () => number) {}

  private obj(key: string, o: { bytes: Uint8Array; uploaded: number }): BackupObject {
    return { key, size: o.bytes.byteLength, uploaded: new Date(o.uploaded) };
  }
  async head(key: string): Promise<BackupObject | null> {
    const o = this.objects.get(key);
    return o ? this.obj(key, o) : null;
  }
  async get(key: string): Promise<{ body: ReadableStream; size: number } | null> {
    const o = this.objects.get(key);
    return o ? { body: new Blob([o.bytes as BlobPart]).stream() as ReadableStream, size: o.bytes.byteLength } : null;
  }
  async put(key: string, value: ArrayBuffer): Promise<void> {
    this.objects.set(key, { bytes: new Uint8Array(value.slice(0)), uploaded: this.clock() });
  }
  async delete(keys: string | string[]): Promise<void> {
    const list = Array.isArray(keys) ? keys : [keys];
    this.deleteCalls.push(list.length);
    for (const k of list) this.objects.delete(k);
  }
  async list(options: { prefix: string; limit?: number; cursor?: string }): Promise<{ objects: BackupObject[]; truncated: boolean; cursor?: string }> {
    this.listCalls++;
    const limit = options.limit ?? 1000;
    const keys = [...this.objects.keys()].filter((k) => k.startsWith(options.prefix)).sort();
    const start = options.cursor ? Number(options.cursor) : 0;
    const page = keys.slice(start, start + limit);
    const out = { objects: page.map((k) => this.obj(k, this.objects.get(k)!)), truncated: start + limit < keys.length, cursor: String(start + limit) };
    if (this.afterList) {
      const hook = this.afterList;
      this.afterList = null;
      await hook();
    }
    return out;
  }
  /** Test seam: store bytes at a key with a given age. */
  seed(key: string, bytes = 40, uploaded = this.clock()): void {
    this.objects.set(key, { bytes: new Uint8Array(bytes).fill(1), uploaded });
  }
  keys(): string[] {
    return [...this.objects.keys()].sort();
  }
}

/** 64 lower-case hex characters, distinct per `i`. */
export const chunkId = (i: number) => i.toString(16).padStart(64, "0");

/** A sealed-looking object: the format byte (1) then filler, `size` bytes long. */
export function sealedBytes(size: number, first = 1): Uint8Array {
  const b = new Uint8Array(size).fill(7);
  b[0] = first;
  return b;
}

const b64 = (u: Uint8Array) => {
  let s = "";
  for (const c of u) s += String.fromCharCode(c);
  return btoa(s);
};

/** An Ed25519 keypair standing in for the one derived from the recovery words. */
export async function recoveryKeypair() {
  const subtle = crypto.subtle as unknown as {
    generateKey(a: unknown, e: boolean, u: string[]): Promise<{ publicKey: unknown; privateKey: unknown }>;
    exportKey(f: string, k: unknown): Promise<ArrayBuffer>;
    sign(a: unknown, k: unknown, d: Uint8Array): Promise<ArrayBuffer>;
  };
  const kp = await subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]);
  const publicKey = b64(new Uint8Array(await subtle.exportKey("raw", kp.publicKey)));
  return {
    publicKey,
    sign: async (message: string) => b64(new Uint8Array(await subtle.sign({ name: "Ed25519" }, kp.privateKey, new TextEncoder().encode(message)))),
  };
}
