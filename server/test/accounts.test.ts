import { it, expect, beforeEach } from "vitest";
import {
  getOrCreateAccount,
  findAccountByGoogleSub,
  findDeviceByPublicKey,
  findDeviceById,
  listDevicesForAccount,
  approveDevice,
  revokeDevice,
  setDeviceName,
  countDevicesForAccount,
  countActiveDevicesForAccount,
  enrollDevice,
  staleDuplicatesOf,
  revokeIfSilentSince,
  touchLastSeen,
  type DeviceRecord,
} from "../src/accounts";
import { FakeSqlExecutor } from "./testHelpers/fakeSqlExecutor";

let db: FakeSqlExecutor;

beforeEach(() => {
  db = new FakeSqlExecutor();
});

it("finds no account for a google_sub that has never signed in", async () => {
  expect(await findAccountByGoogleSub(db, "google-sub-1")).toBeNull();
});

it("creates a new account with the given data-plane database name and url", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  expect(account.email).toBe("user@example.com");
  expect(account.googleSub).toBe("google-sub-1");
  expect(account.dataDbName).toBe("kestrel-sync-abc123");
  expect(account.dataDbUrl).toBe("https://kestrel-sync-abc123-test-org.turso.io");
});

it("returns the same account (and its original data-plane database name and url) on a later sign-in", async () => {
  const first = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  const second = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    2000,
    "whimbrel-sync-DIFFERENT-name",
    "https://whimbrel-sync-DIFFERENT-name-test-org.turso.io",
  );
  expect(second.id).toBe(first.id);
  expect(second.dataDbName).toBe("kestrel-sync-abc123");
  expect(second.dataDbUrl).toBe("https://kestrel-sync-abc123-test-org.turso.io");
});

it("finds an existing account via findAccountByGoogleSub", async () => {
  const created = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  const found = await findAccountByGoogleSub(db, "google-sub-1");
  expect(found).toEqual(created);
});

it("gives two different accounts different ids and different data-plane databases", async () => {
  const a = await getOrCreateAccount(
    db,
    "a@example.com",
    "google-sub-a",
    1000,
    "whimbrel-sync-aaa",
    "https://whimbrel-sync-aaa-test-org.turso.io",
  );
  const b = await getOrCreateAccount(
    db,
    "b@example.com",
    "google-sub-b",
    1000,
    "whimbrel-sync-bbb",
    "https://whimbrel-sync-bbb-test-org.turso.io",
  );
  expect(a.id).not.toBe(b.id);
  expect(a.dataDbName).not.toBe(b.dataDbName);
  expect(a.dataDbUrl).not.toBe(b.dataDbUrl);
});

it("finds no device for a public key that was never enrolled", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  const found = await findDeviceByPublicKey(db, account.id, "some-public-key");
  expect(found).toBeNull();
});

it("counts zero devices for a brand new account", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  expect(await countDevicesForAccount(db, account.id)).toBe(0);
  expect(await countActiveDevicesForAccount(db, account.id)).toBe(0);
});

it("enrolls the first device as approved and a later device as pending", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );

  const first = await enrollDevice(db, account.id, "device-a-key", "approved", 1000);
  expect(first.status).toBe("approved");
  expect(await countDevicesForAccount(db, account.id)).toBe(1);

  const second = await enrollDevice(db, account.id, "device-b-key", "pending", 2000);
  expect(second.status).toBe("pending");
  expect(await countDevicesForAccount(db, account.id)).toBe(2);
});

it("finds an enrolled device by its public key", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  await enrollDevice(db, account.id, "device-a-key", "approved", 1000);

  const found = await findDeviceByPublicKey(db, account.id, "device-a-key");

  expect(found).not.toBeNull();
  expect(found?.status).toBe("approved");
  expect(found?.accountId).toBe(account.id);
});

it("counts only non-revoked devices as active, unlike countDevicesForAccount", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  await enrollDevice(db, account.id, "device-a-key", "approved", 1000);
  await enrollDevice(db, account.id, "device-b-key", "revoked", 2000);

  expect(await countActiveDevicesForAccount(db, account.id)).toBe(1);
  expect(await countDevicesForAccount(db, account.id)).toBe(2);
});

it("returns null from findDeviceById for an id that was never enrolled", async () => {
  expect(await findDeviceById(db, "no-such-device")).toBeNull();
});

it("finds an enrolled device by its id", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  const device = await enrollDevice(db, account.id, "device-a-key", "approved", 1000);

  const found = await findDeviceById(db, device.id);

  expect(found).not.toBeNull();
  expect(found?.id).toBe(device.id);
  expect(found?.publicKey).toBe("device-a-key");
});

it("lists every device for an account and none for another", async () => {
  const accountA = await getOrCreateAccount(
    db,
    "a@example.com",
    "google-sub-a",
    1000,
    "whimbrel-sync-aaa",
    "https://whimbrel-sync-aaa-test-org.turso.io",
  );
  const accountB = await getOrCreateAccount(
    db,
    "b@example.com",
    "google-sub-b",
    1000,
    "whimbrel-sync-bbb",
    "https://whimbrel-sync-bbb-test-org.turso.io",
  );
  await enrollDevice(db, accountA.id, "device-a1-key", "approved", 1000);
  await enrollDevice(db, accountA.id, "device-a2-key", "pending", 2000);
  await enrollDevice(db, accountB.id, "device-b1-key", "approved", 1000);

  const devicesForA = await listDevicesForAccount(db, accountA.id);
  const devicesForB = await listDevicesForAccount(db, accountB.id);

  expect(devicesForA).toHaveLength(2);
  expect(devicesForA.map((d) => d.publicKey).sort()).toEqual(["device-a1-key", "device-a2-key"]);
  expect(devicesForB).toHaveLength(1);
  expect(devicesForB[0].publicKey).toBe("device-b1-key");
});

it("returns an empty list for an account with no devices", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  expect(await listDevicesForAccount(db, account.id)).toEqual([]);
});

it("flips a pending device's status to approved", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  const device = await enrollDevice(db, account.id, "device-a-key", "pending", 1000);

  await approveDevice(db, device.id);

  const found = await findDeviceById(db, device.id);
  expect(found?.status).toBe("approved");
});

it("marks a device revoked and records when", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  const device = await enrollDevice(db, account.id, "device-a-key", "approved", 1000);

  await revokeDevice(db, device.id, 2000);

  const found = await findDeviceById(db, device.id);
  expect(found?.status).toBe("revoked");
  expect(found?.revokedAtUnixMs).toBe(2000);
});

it("sets a device's name", async () => {
  const account = await getOrCreateAccount(
    db,
    "user@example.com",
    "google-sub-1",
    1000,
    "kestrel-sync-abc123",
    "https://kestrel-sync-abc123-test-org.turso.io",
  );
  const device = await enrollDevice(db, account.id, "device-a-key", "approved", 1000);

  await setDeviceName(db, device.id, "MacBook Pro");

  const found = await findDeviceById(db, device.id);
  expect(found?.name).toBe("MacBook Pro");
});

// staleDuplicatesOf (#1279): the old entries a re-enrolled device replaces.
const dev = (o: Partial<DeviceRecord> & { id: string }): DeviceRecord => ({
  platform: "android",
  accountId: "a",
  publicKey: `k-${o.id}`,
  name: "iPhone",
  status: "approved",
  enrolledAtUnixMs: 1,
  revokedAtUnixMs: null,
  lastSeenUnixMs: 5,
  replacesDeviceId: null,
  ...o,
});
const fresh = dev({ id: "new", status: "pending", enrolledAtUnixMs: 10, lastSeenUnixMs: null });
const ids = (ds: DeviceRecord[]) => ds.map((d) => d.id);

it("matches an approved same-name same-platform device silent since the new one enrolled", () => {
  expect(ids(staleDuplicatesOf([dev({ id: "old" }), fresh], fresh, "approver"))).toEqual(["old"]);
});

it("ignores a device seen after the new one enrolled", () => {
  expect(staleDuplicatesOf([dev({ id: "old", lastSeenUnixMs: 11 }), fresh], fresh, "approver")).toEqual([]);
});

it("uses enrolment time when a device has never been seen", () => {
  const old = dev({ id: "old", lastSeenUnixMs: null, enrolledAtUnixMs: 3 });
  expect(ids(staleDuplicatesOf([old, fresh], fresh, "approver"))).toEqual(["old"]);
});

it("ignores other names, other platforms, other accounts, pending and revoked devices", () => {
  const others = [
    dev({ id: "name", name: "iPad" }),
    dev({ id: "platform", platform: "mac" }),
    dev({ id: "account", accountId: "b" }),
    dev({ id: "pending", status: "pending" }),
    dev({ id: "revoked", status: "revoked", revokedAtUnixMs: 6 }),
    dev({ id: "resetting", status: "resetting" }),
  ];
  expect(staleDuplicatesOf([...others, fresh], fresh, "approver")).toEqual([]);
});

it("never matches when the new device has no name", () => {
  const unnamed = { ...fresh, name: null };
  expect(staleDuplicatesOf([dev({ id: "old", name: null }), unnamed], unnamed, "approver")).toEqual([]);
});

it("never matches cloud runners", () => {
  const runner = { ...fresh, platform: "cloud" };
  expect(staleDuplicatesOf([dev({ id: "old", platform: "cloud" }), runner], runner, "approver")).toEqual([]);
});

it("never matches the approver", () => {
  expect(staleDuplicatesOf([dev({ id: "approver" }), fresh], fresh, "approver")).toEqual([]);
});

it("returns every match", () => {
  const list = [dev({ id: "old1" }), dev({ id: "old2", lastSeenUnixMs: 9 }), fresh];
  expect(ids(staleDuplicatesOf(list, fresh, "approver"))).toEqual(["old1", "old2"]);
});

it("never matches iPhones, which all report the same generic name", () => {
  const phone = { ...fresh, platform: "ios" };
  expect(staleDuplicatesOf([dev({ id: "old", platform: "ios" }), phone], phone, "approver")).toEqual([]);
});

it("matches Android phones and computers", () => {
  for (const platform of ["android", "mac", "windows"]) {
    const d = { ...fresh, platform };
    expect(ids(staleDuplicatesOf([dev({ id: "old", platform }), d], d, "approver"))).toEqual(["old"]);
  }
});

it("revokeIfSilentSince revokes only an approved device still silent since the given time", async () => {
  const db = new FakeSqlExecutor();
  const account = await getOrCreateAccount(db, "o@example.com", "sub", 1, "d", "https://d");
  const silent = await enrollDevice(db, account.id, "k1", "approved", 3, "android");
  const back = await enrollDevice(db, account.id, "k2", "approved", 3, "android");
  await touchLastSeen(db, account.id, back.id, 12);
  expect(await revokeIfSilentSince(db, silent.id, 10, 20)).toBe(true);
  expect(await revokeIfSilentSince(db, back.id, 10, 20)).toBe(false);
  expect((await findDeviceById(db, silent.id))?.status).toBe("revoked");
  expect((await findDeviceById(db, back.id))?.status).toBe("approved");
  expect(await revokeIfSilentSince(db, silent.id, 10, 21)).toBe(false);
});
