import { getSecret } from "astro:env/server";
import type { APIRoute } from "astro";
import { stripe } from "../../../lib/stripe";
import type Stripe from "stripe";
import { syncSubscriptionEvent } from "../../../lib/subscriptions";

export const POST: APIRoute = async ({ request }) => {
  const signature = request.headers.get("stripe-signature");
  const signingSecret = getSecret("STRIPE_WEBHOOK_SECRET");

  if (!signature || !signingSecret) {
    return new Response("Missing signature or secret", { status: 400 });
  }

  const rawBody = await request.text();
  let event: Stripe.Event;

  try {
    event = stripe.webhooks.constructEvent(rawBody, signature, signingSecret);
  } catch {
    console.error("Webhook signature verification failed");
    return new Response("Invalid webhook signature", { status: 400 });
  }

  try {
    switch (event.type) {
      case "checkout.session.completed":
      case "checkout.session.async_payment_succeeded":
      case "checkout.session.async_payment_failed": {
        const session = event.data.object;
        if (session.mode === "subscription" && session.subscription && session.client_reference_id) {
          await syncSubscriptionEvent(typeof session.subscription === "string"
            ? session.subscription : session.subscription.id);
        }
        break;
      }
      case "customer.subscription.created":
      case "customer.subscription.resumed":
      case "customer.subscription.paused":
      case "customer.subscription.updated":
      case "customer.subscription.deleted":
        await syncSubscriptionEvent(event.data.object.id);
        break;
      case "invoice.paid":
      case "invoice.payment_failed": {
        const invoice = event.data.object;
        const sub = invoice.parent?.subscription_details?.subscription ??
          (invoice as Stripe.Invoice & { subscription?: string | Stripe.Subscription }).subscription;
        if (sub) await syncSubscriptionEvent(typeof sub === "string" ? sub : sub.id);
        break;
      }
    }
  } catch (dbError) {
    console.error("Stripe reconciliation failed", event.id, event.type, dbError instanceof Error ? dbError.message : "Unknown error");
    return new Response("Billing reconciliation failed", { status: 500 });
  }

  return new Response(JSON.stringify({ received: true }), { status: 200 });
};
