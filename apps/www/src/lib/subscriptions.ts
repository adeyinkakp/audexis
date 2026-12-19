import { getSecret } from "astro:env/server";
import Stripe from "stripe";
import { eq } from "drizzle-orm";
import { db } from "../db";
import { user } from "../db/schema";
import { stripe } from "./stripe";
import { hashSecret, privateHeaders } from "./desktop-auth-protocol";

const requestOptions = { timeout: 5_000, maxNetworkRetries: 1 };
const checkoutVersion = "billing-address-v1";
type Subscriber = typeof user.$inferSelect;
type Transaction = Parameters<Parameters<typeof db.transaction>[0]>[0];

export class BillingError extends Error {
  constructor(
    public code: string,
    message: string,
    public status = 409,
  ) {
    super(message);
  }
}

export function billingErrorMessage(error: unknown) {
  return error instanceof BillingError
    ? error.message
    : "Billing is temporarily unavailable. Please try again shortly.";
}

export function billingErrorResponse(error: unknown) {
  return Response.json(
    {
      error: billingErrorMessage(error),
      code: error instanceof BillingError ? error.code : "BILLING_UNAVAILABLE",
    },
    {
      status: error instanceof BillingError ? error.status : 503,
      headers: privateHeaders,
    },
  );
}

function priceId() {
  const price = getSecret("STRIPE_AUDEXIS_PRICE_ID")?.trim();
  if (!price) throw new Error("Missing Audexis Stripe price");
  return price;
}

function mismatch() {
  return new BillingError(
    "BILLING_ACCOUNT_MISMATCH",
    "We couldn’t verify this subscription for your account. Please contact support.",
  );
}

function objectId(value: string | { id: string } | null) {
  return typeof value === "string" ? value : value?.id;
}

function missing(error: unknown) {
  return (
    error instanceof Stripe.errors.StripeInvalidRequestError &&
    error.code === "resource_missing"
  );
}

async function lockedSubscriber(tx: Transaction, userId: string) {
  const [account] = await tx
    .select()
    .from(user)
    .where(eq(user.id, userId))
    .for("update");
  if (!account)
    throw new BillingError("ACCOUNT_NOT_FOUND", "Account not found.", 404);
  return account;
}

const entitled = (status: string) =>
  status === "active" || status === "trialing";
export const hasOpenSubscription = (status: string | null) =>
  !!status && status !== "canceled" && status !== "incomplete_expired";

function matchesPlan(sub: Stripe.Subscription, userId: string, price: string) {
  return (
    (!sub.metadata.userId || sub.metadata.userId === userId) &&
    sub.items.data.some((item) => item.price.id === price)
  );
}

async function sync(
  tx: Transaction,
  account: Subscriber,
  incoming?: Stripe.Subscription,
) {
  const price = priceId();
  let customer = account.stripeCustomerId;
  if (incoming) {
    const id = objectId(incoming.customer);
    if (
      !id ||
      (customer && customer !== id) ||
      (!customer && incoming.metadata.userId !== account.id) ||
      !matchesPlan(incoming, account.id, price)
    )
      throw mismatch();
    customer = id;
  }
  if (!customer && account.stripeSubscriptionId) {
    try {
      const previous = await stripe.subscriptions.retrieve(
        account.stripeSubscriptionId,
        {},
        requestOptions,
      );
      if (matchesPlan(previous, account.id, price))
        customer = objectId(previous.customer) ?? null;
    } catch (error) {
      if (!missing(error)) throw error;
    }
  }

  let selected: Stripe.Subscription | undefined;
  if (customer) {
    try {
      const profile = await stripe.customers.retrieve(
        customer,
        {},
        requestOptions,
      );
      if (profile.deleted) customer = null;
      else if (
        profile.metadata.userId &&
        profile.metadata.userId !== account.id
      )
        throw mismatch();
    } catch (error) {
      if (!missing(error)) throw error;
      customer = null;
    }
  }
  if (customer) {
    const subscriptions = stripe.subscriptions.list(
      { customer, price, status: "all", limit: 100 },
      requestOptions,
    );
    for await (const sub of subscriptions) {
      if (
        !matchesPlan(sub, account.id, price) ||
        !hasOpenSubscription(sub.status)
      )
        continue;

      selected ??= sub;
      if (entitled(sub.status)) {
        selected = sub;
        break;
      }
    }
  }
  const item = selected?.items.data.find((item) => item.price.id === price);
  const end = item?.current_period_end;
  const until =
    end && Number.isFinite(end)
      ? new Date(Math.min(end, selected?.cancel_at ?? end) * 1000)
      : null;
  const fields = {
    stripeCustomerId: customer,
    stripeSubscriptionId: selected?.id ?? null,
    subscriptionStatus: selected?.status ?? null,
    subscriptionTier: selected && entitled(selected.status) ? "standard" : null,
    currentPeriodEnd: until,
  };
  const changed =
    account.stripeCustomerId !== fields.stripeCustomerId ||
    account.stripeSubscriptionId !== fields.stripeSubscriptionId ||
    account.subscriptionStatus !== fields.subscriptionStatus ||
    account.subscriptionTier !== fields.subscriptionTier ||
    account.currentPeriodEnd?.getTime() !== until?.getTime();
  const [subscriber] = changed
    ? await tx
        .update(user)
        .set(fields)
        .where(eq(user.id, account.id))
        .returning()
    : [account];
  return {
    subscriber,
    ending: !!(selected?.cancel_at_period_end || selected?.cancel_at),
    cancellationDate: selected?.cancel_at
      ? new Date(selected.cancel_at * 1000)
      : null,
  };
}

export async function refreshSubscription(userId: string, sessionId?: string) {
  let incoming: Stripe.Subscription | undefined;
  if (sessionId) {
    if (!/^cs_[a-zA-Z0-9_]{1,240}$/.test(sessionId)) throw mismatch();
    const session = await stripe.checkout.sessions.retrieve(
      sessionId,
      { expand: ["subscription"] },
      requestOptions,
    );
    if (
      session.mode !== "subscription" ||
      session.status !== "complete" ||
      session.client_reference_id !== userId ||
      !session.subscription ||
      typeof session.subscription === "string" ||
      objectId(session.customer) !== objectId(session.subscription.customer) ||
      session.subscription.metadata.userId !== userId
    )
      throw mismatch();
    incoming = session.subscription;
  }
  return db.transaction(async (tx) =>
    sync(tx, await lockedSubscriber(tx, userId), incoming),
  );
}

export async function syncSubscriptionEvent(subscriptionId: string) {
  const sub = await stripe.subscriptions.retrieve(
    subscriptionId,
    {},
    requestOptions,
  );
  const customer = objectId(sub.customer);
  if (!customer) return;
  const [linked] = await db
    .select({ id: user.id })
    .from(user)
    .where(eq(user.stripeCustomerId, customer));
  const id = linked?.id ?? sub.metadata.userId;
  if (!id) return;
  await db.transaction(async (tx) => {
    const account = await lockedSubscriber(tx, id);
    if (account.stripeCustomerId && account.stripeCustomerId !== customer)
      return;

    if (account.stripeCustomerId) await sync(tx, account);
    else if (matchesPlan(sub, id, priceId())) await sync(tx, account, sub);
  });
}

async function findOrCreateCustomer(account: Subscriber) {
  const userId = account.id;
  let customer: string | undefined;
  const profiles = stripe.customers.list(
    { email: account.email, limit: 100 },
    requestOptions,
  );
  for await (const profile of profiles) {
    if (profile.metadata.userId !== userId) continue;
    if (customer && customer !== profile.id) throw mismatch();
    customer = profile.id;
  }
  if (customer) return customer;

  const profile = await stripe.customers.create(
    { email: account.email, metadata: { userId } },
    {
      ...requestOptions,
      idempotencyKey: hashSecret(
        JSON.stringify(["customer", userId, account.stripeCustomerId]),
      ),
    },
  );
  return profile.id;
}

export async function startCheckout(userId: string, origin: string) {
  const result = await checkoutAttempt(userId, origin);
  if (result) return result;

  const retry = await checkoutAttempt(userId, origin, false);
  if (!retry) throw mismatch();
  return retry;
}

async function checkoutAttempt(
  userId: string,
  origin: string,
  allowLink = true,
) {
  return db.transaction(async (tx) => {
    const account = await lockedSubscriber(tx, userId);
    const price = priceId();

    let previous: Stripe.Checkout.Session | undefined;
    if (account.stripeCustomerId) {
      try {
        const sessions = await stripe.checkout.sessions.list(
          { customer: account.stripeCustomerId, limit: 100 },
          requestOptions,
        );
        const own = sessions.data.filter(
          (s) => s.mode === "subscription" && s.client_reference_id === userId,
        );
        previous = own.find((s) => s.status === "open") ?? own[0];
      } catch (error) {
        if (!missing(error)) throw error;
      }
    }
    const { subscriber } = await sync(tx, account);
    if (hasOpenSubscription(subscriber.subscriptionStatus)) {
      return { portal: true } as const;
    }
    const customer = subscriber.stripeCustomerId;
    if (!customer) {
      if (!allowLink) return null;
      const id = await findOrCreateCustomer(account);
      await tx
        .update(user)
        .set({ stripeCustomerId: id })
        .where(eq(user.id, userId));
      return null;
    }
    if (
      previous?.status === "open" &&
      previous.url &&
      objectId(previous.customer) === customer
    ) {
      if (
        previous.metadata?.priceId === price &&
        previous.metadata.checkoutVersion === checkoutVersion
      )
        return { url: previous.url };
      await stripe.checkout.sessions.expire(previous.id, {}, requestOptions);
    }
    const session = await stripe.checkout.sessions.create(
      {
        mode: "subscription",
        customer,
        client_reference_id: userId,
        automatic_tax: { enabled: true },
        customer_update: { address: "auto" },
        metadata: { priceId: price, checkoutVersion },
        subscription_data: { metadata: { userId } },
        line_items: [{ price, quantity: 1 }],
        success_url: `${origin}/dashboard?session_id={CHECKOUT_SESSION_ID}`,
        cancel_url: `${origin}/dashboard?payment=cancelled`,
      },
      {
        ...requestOptions,
        idempotencyKey: hashSecret(
          JSON.stringify([
            "checkout",
            checkoutVersion,
            userId,
            customer,
            price,
            previous?.id,
          ]),
        ),
      },
    );
    if (!session.url) throw new Error("Missing Stripe Checkout URL");
    return { url: session.url };
  });
}
