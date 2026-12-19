import { and, gt, isNotNull, or } from "drizzle-orm";
import { db } from "../db";
import { user } from "../db/schema";
import { hasCloudSubscription } from "./desktop-auth-protocol";
import { refreshSubscription } from "./subscriptions";

type Subscriber = typeof user.$inferSelect;
const pending = new Map<string, Promise<Subscriber>>();
const verified = new Map<
  string,
  { subscription: string | null; active: boolean; until: number }
>();

export async function cloudAccess(account: Subscriber) {
  if (!account.stripeCustomerId && !account.stripeSubscriptionId) return false;
  const cached = verified.get(account.id);
  const active = hasCloudSubscription(account);
  if (
    cached &&
    cached.until > Date.now() &&
    cached.active === active &&
    cached.subscription === account.stripeSubscriptionId
  )
    return active;
  let request = pending.get(account.id);
  if (!request) {
    request = refreshSubscription(account.id)
      .then(({ subscriber }) => {
        const active = hasCloudSubscription(subscriber);
        const ttl = active ? 15 * 60_000 : 60_000;
        const entry = {
          subscription: subscriber.stripeSubscriptionId,
          active,
          until: Date.now() + ttl,
        };
        verified.set(account.id, entry);
        setTimeout(() => {
          if (verified.get(account.id) === entry) verified.delete(account.id);
        }, ttl).unref();
        return subscriber;
      })
      .finally(() => pending.delete(account.id));
    pending.set(account.id, request);
  }
  return hasCloudSubscription(await request);
}

async function reconcileAccounts() {
  let cursor: string | undefined;
  for (;;) {
    const accounts = await db
      .select({ id: user.id })
      .from(user)
      .where(
        and(
          or(
            isNotNull(user.stripeSubscriptionId),
            isNotNull(user.stripeCustomerId),
          ),
          cursor ? gt(user.id, cursor) : undefined,
        ),
      )
      .orderBy(user.id)
      .limit(100);
    if (!accounts.length) break;
    for (const { id } of accounts) {
      try {
        await refreshSubscription(id);
      } catch {
        console.error("Subscription reconciliation failed for account", id);
      }
    }
    cursor = accounts[accounts.length - 1].id;
  }
}

export function startReconciliation() {
  async function run() {
    try {
      await reconcileAccounts();
    } catch {
      console.error("Could not query accounts for subscription reconciliation");
    } finally {
      setTimeout(run, 6 * 60 * 60 * 1000).unref();
    }
  }
  void run();
}
