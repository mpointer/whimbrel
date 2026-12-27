import type { Env } from "./index";
import { isUnlimited } from "./allowlist";
import { deleteAccountDatabase } from "./turso";
import { stripeRequest } from "./stripe";
import { EMAIL_FROM, EMAIL_REPLY_TO, sendEmail } from "./email";
import { BACKUP_LIMITS, queueAccountPurge } from "./backup";
import {
  accountsToDelete,
  accountsToWarn,
  backfillLastSeen,
  pruneDeletedDevices,
  claimInactiveForDeletion,
  clearResetNotice,
  deleteAccountRows,
  deletePendingDevice,
  endPlan,
  expiredRetiredDatabases,
  findAccountById,
  forgetRetiredDatabase,
  isCurrentDatabase,
  listedMarks,
  markWarned,
  pendingResetNotices,
  recoverStuckReset,
  retiredDatabasesForAccount,
  staleDeletionClaims,
  stuckResettingDevices,
  swapDevices,
  type AccountRecord,
  type SqlExecutor,
} from "./accounts";

const MINUTE = 60 * 1000;
const DAY = 24 * 60 * MINUTE;
const INACTIVE_MS = 180 * DAY;
const WARNING_MS = 14 * DAY;
const SWAP_EXPIRY_MS = 7 * DAY;
const RETIRED_DB_MS = 30 * DAY;
const STUCK_RESET_MS = 10 * MINUTE;
const STUCK_DELETION_MS = 10 * MINUTE;

const turso = (env: Env) => ({ platformApiToken: env.TURSO_PLATFORM_API_TOKEN, organizationSlug: env.TURSO_ORG_SLUG });

/** Deletes a retired database unless an account uses it now (checked right
 * before the Turso call); the row goes only after Turso confirms. */
async function deleteRetired(db: SqlExecutor, env: Env, name: string): Promise<void> {
  if (await isCurrentDatabase(db, name)) return;
  await deleteAccountDatabase(turso(env), name);
  await forgetRetiredDatabase(db, name);
}

/** Cancels the account's Stripe subscription at once (no proration, no
 * invoice, no refund). Only the stored subscription id is touched, because
 * the Stripe account is shared with another product. A free plan with a
 * stored subscription may still be billing (unpaid, paused), so it is read
 * first and cancelled unless Stripe says it has ended. Nothing here blocks the
 * deletion. Anything but a 2xx (a 404 too, since a wrong or test/live key
 * also gets one) alerts the alert address to check by hand; the log carries
 * ids only, never the person's email address. The plan ends and the stored
 * id is cleared after either outcome, so a retried deletion neither cancels
 * nor alerts again. */
async function cancelSubscription(db: SqlExecutor, env: Env, account: AccountRecord, fetcher: typeof fetch): Promise<void> {
  const subscriptionId = account.stripeSubscriptionId;
  if (!subscriptionId) return;
  if (account.plan !== "cloud" && env.STRIPE_SECRET_KEY) {
    const got = await stripeRequest(env.STRIPE_SECRET_KEY, "GET", `subscriptions/${encodeURIComponent(subscriptionId)}`, {}, fetcher);
    if (got.ok && (got.body?.status === "canceled" || got.body?.status === "incomplete_expired")) return await endPlan(db, account.id);
  }
  const res = env.STRIPE_SECRET_KEY
    ? await stripeRequest(env.STRIPE_SECRET_KEY, "DELETE", `subscriptions/${encodeURIComponent(subscriptionId)}`, {}, fetcher)
    : { ok: false, status: 0, body: null };
  if (!res.ok) await alertCancelFailed(env, account, subscriptionId, res.status, fetcher);
  await endPlan(db, account.id);
}

async function alertCancelFailed(env: Env, account: AccountRecord, subscriptionId: string, status: number, fetcher: typeof fetch) {
  console.error("billing: cancel failed", status, subscriptionId);
  const missing = status === 404;
  const sent =
    !!env.RESEND_API_KEY &&
    (await sendEmail(
      env.RESEND_API_KEY,
      {
        from: EMAIL_FROM,
        to: EMAIL_REPLY_TO,
        subject: "Cancel a Whimbrel Cloud subscription by hand",
        text:
          `Account ${account.id} was deleted, but its subscription ${subscriptionId} ` +
          `(customer ${account.stripeCustomerId ?? "unknown"}) ` +
          (missing
            ? "was not found in Stripe (a wrong or test/live key does this too). Check it by hand: it may still be charging. "
            : "could not be cancelled. Cancel it by hand in Stripe. ") +
          "No refund was issued.",
      },
      fetcher,
    ));
  if (!sent) console.error("billing: cancel alert not sent", "account", account.id, "subscription", subscriptionId, "customer", account.stripeCustomerId);
}

/** Deletes the account's data database, its retired databases, then its
 * registry rows, after cancelling its Cloud subscription. The caller must already hold the deletion claim
 * (`deleting_since_unix_ms`), which shuts every route out of the account and
 * fences resets. Everything is read fresh after the claim; the caller's
 * account is used only for its id, since its snapshot may predate a reset.
 * Databases go first, so a failure leaves the claimed account for the cron
 * to finish. A retired database that some account is using now is never
 * deleted (the account's own current one is deleted as current). */
export async function deleteAccount(
  db: SqlExecutor,
  env: Env,
  claimed: Pick<AccountRecord, "id">,
  fetcher: typeof fetch = fetch,
): Promise<void> {
  const account = await findAccountById(db, claimed.id);
  if (!account) return;
  await cancelSubscription(db, env, account, fetcher);
  // Hosted backups: queue the purge of the account's whole R2 prefix before its registry rows go (the
  // cron works the queue over as many runs as it takes). A failure leaves the claimed account for the
  // cron's unfinished-deletion step to finish.
  await queueAccountPurge(db, account.id, Date.now());
  for (const name of await retiredDatabasesForAccount(db, account.id)) await deleteRetired(db, env, name);
  await deleteAccountDatabase(turso(env), account.dataDbName);
  await deleteAccountRows(db, account.id);
}

const longDate = (ms: number) =>
  new Date(ms).toLocaleDateString("en-US", { month: "long", day: "numeric", year: "numeric", timeZone: "UTC" });

/** "14:05", UTC. */
const time = (ms: number) => new Date(ms).toISOString().slice(11, 16);

/** Runs `step` on each item; one failure is logged and the rest carry on. */
async function each<T>(label: string, items: T[], step: (item: T) => Promise<boolean | void>): Promise<number> {
  let done = 0;
  for (const item of items) {
    try {
      if ((await step(item)) !== false) done++;
    } catch (err) {
      console.error(`inactivity: ${label} failed`, err);
    }
  }
  return done;
}

/** The daily cron. Every write that follows a read is conditional, because a
 * device can make contact (touchLastSeen) at any point during the run. Without
 * RESEND_API_KEY nothing is sent, so no one is warned and no one is deleted. */
export async function runInactivity(
  db: SqlExecutor,
  env: Env,
  now: number,
  fetcher: typeof fetch,
): Promise<{ warned: number; deleted: number; expiredSwaps: number }> {
  await backfillLastSeen(db, now);
  await pruneDeletedDevices(db, now).catch((err) => console.error("inactivity: deleted device prune failed", err));

  // A reset that crashed mid-way hands its claim back so the device can retry.
  const resetCutoff = now - STUCK_RESET_MS;
  await each("reset recovery", await stuckResettingDevices(db, resetCutoff), (id) => recoverStuckReset(db, id, resetCutoff));

  // A failure keeps the row, so it is retried tomorrow.
  await each("retired database", await expiredRetiredDatabases(db, now - RETIRED_DB_MS), (name) => deleteRetired(db, env, name));

  // A deletion (cron or self-serve) that failed after its claim is finished here.
  const finished = await each("unfinished deletion", await staleDeletionClaims(db, now - STUCK_DELETION_MS), (a) =>
    deleteAccount(db, env, a, fetcher),
  );

  // An account taken off UNLIMITED_EMAILS gets the same 30 days here as its backups do, counted from the
  // nightly run that found it gone. Marked and no longer listed means no run has seen that yet, so it is
  // held too. If the marks can't be read (migration 0012 not applied), no inactive account is warned or
  // deleted: a removed account could not be told apart.
  const marks = await listedMarks(db).catch((err) => {
    console.error("inactivity: listed marks unreadable, no inactive account is warned or deleted", err);
    return null;
  });
  const removedBefore = now - BACKUP_LIMITS.lapseGraceMs;
  /** True unless unlisted, and either never marked or removed at or before `cutoff`. */
  const spared = (a: { id: string; email: string }, cutoff: number) => {
    if (!marks || isUnlimited(a.email, env.UNLIMITED_EMAILS)) return true;
    if (!marks.has(a.id)) return false;
    const removedAt = marks.get(a.id);
    return removedAt == null || removedAt > cutoff;
  };

  const apiKey = env.RESEND_API_KEY;
  let warned = 0;
  if (apiKey) {
    await each("reset notice", await pendingResetNotices(db), async (a) => {
      const sent = await sendEmail(
        apiKey,
        {
          from: EMAIL_FROM,
          to: a.email,
          replyTo: EMAIL_REPLY_TO,
          subject: "Your Whimbrel sync was reset",
          text:
            `On ${longDate(a.resetAtUnixMs)} at ${time(a.resetAtUnixMs)} UTC, a new computer started your Whimbrel sync fresh. ` +
            "It made a new encryption key, and all your other devices were signed out of sync. " +
            "Nothing on your devices themselves was deleted.\n\nIf this wasn't you, reply to this email.",
        },
        fetcher,
      );
      if (sent) await clearResetNotice(db, a.id, a.resetAtUnixMs);
      return sent;
    });

    const seenBefore = now - INACTIVE_MS;
    const toWarn = (await accountsToWarn(db, seenBefore)).filter((a) => !spared(a, removedBefore + WARNING_MS));
    warned = await each("warning", toWarn, async (a) => {
      const date = longDate(now + WARNING_MS);
      const sent = await sendEmail(
        apiKey,
        {
          from: EMAIL_FROM,
          to: a.email,
          replyTo: EMAIL_REPLY_TO,
          subject: `Your Whimbrel sync data will be deleted on ${date}`,
          text:
            "None of your devices has connected to Whimbrel sync for six months. " +
            `Open Whimbrel on any of your devices before ${date} to keep your synced data. ` +
            "Nothing on your devices themselves will be deleted.",
        },
        fetcher,
      );
      // A failed send leaves warned_at empty, so it is retried tomorrow and
      // the 14 days only start once a warning has actually gone out.
      if (sent) await markWarned(db, a.id, now, seenBefore);
      return sent;
    });
  }

  // The claim re-checks inactivity atomically, so an account that made
  // contact since this read is skipped, and from the claim on no route can
  // use it (so nothing can reconnect halfway through the deletion).
  const toDelete = (await accountsToDelete(db, now - WARNING_MS)).filter((a) => !spared(a, removedBefore));
  // The claim is the commit point: once it succeeds the account is deleted,
  // by this run or, if this attempt fails, by a later run's unfinished step.
  const deleted =
    finished +
    (await each("deletion", toDelete, async (a) => {
      if (!(await claimInactiveForDeletion(db, a.id, now, now - WARNING_MS, removedBefore))) return false;
      await deleteAccount(db, env, a, fetcher);
    }));

  // Abandoned swaps expire, except one that a kept swap still points at
  // (directly or down a chain), so expiry never leaves a dangling link.
  const swaps = await swapDevices(db);
  const keep = new Set(swaps.filter((s) => s.status === "resetting" || s.enrolledAtUnixMs >= now - SWAP_EXPIRY_MS).map((s) => s.id));
  for (let grew = true; grew; ) {
    grew = false;
    for (const s of swaps) {
      if (keep.has(s.id) && swaps.some((t) => t.id === s.replacesDeviceId) && !keep.has(s.replacesDeviceId)) {
        keep.add(s.replacesDeviceId);
        grew = true;
      }
    }
  }
  const expiredSwaps = await each(
    "swap expiry",
    swaps.filter((s) => !keep.has(s.id)),
    (s) => deletePendingDevice(db, s.id),
  );

  return { warned, deleted, expiredSwaps };
}
