import { getSecret } from "astro:env/server";
import { defineMiddleware } from "astro:middleware";

let billingStarted = false;

export const onRequest = defineMiddleware(async (context, next) => {
  context.locals.user = null;
  context.locals.session = null;

  if (context.isPrerendered) return next();

  if (import.meta.env.PROD && !billingStarted &&
      getSecret("STRIPE_SECRET_KEY") && getSecret("STRIPE_AUDEXIS_PRICE_ID")) {
    billingStarted = true;
    void import("./lib/billing-reconciliation")
      .then(({ startReconciliation }) => startReconciliation())
      .catch(() => {
        billingStarted = false;
        console.error("Could not start billing reconciliation");
      });
  }

  const { auth } = await import("./lib/auth");
  const isAuthed = await auth.api.getSession({
    headers: context.request.headers,
  });

  if (isAuthed) {
    context.locals.user = isAuthed.user;
    context.locals.session = isAuthed.session;
  }

  return next();
});
