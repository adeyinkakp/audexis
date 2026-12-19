import type { APIRoute } from "astro";
import Stripe from "stripe";
import { privateHeaders, sameOriginPost } from "../../lib/desktop-auth-protocol";
import { BillingError, billingErrorResponse, startCheckout } from "../../lib/subscriptions";

export const POST: APIRoute = async ({ request, locals }) => {
  if (!sameOriginPost(request))
    return Response.json({ error: "Invalid request origin" }, { status: 403, headers: privateHeaders });
  if (!locals.user)
    return Response.json({ error: "Unauthorized" }, { status: 401, headers: privateHeaders });
  try {
    const result = await startCheckout(locals.user.id, new URL(request.url).origin);
    return Response.json(result, { headers: privateHeaders });
  } catch (error) {
    if (error instanceof Stripe.errors.StripeError) {
      console.error("Could not start Stripe Checkout", {
        type: error.type,
        code: error.code,
        status: error.statusCode,
        requestId: error.requestId,
        param: error.param,
      });
    } else {
      console.error("Could not start Stripe Checkout", {
        type: error instanceof Error ? error.name : "UnknownError",
        code: error instanceof BillingError ? error.code : undefined,
      });
    }
    return billingErrorResponse(error);
  }
};
