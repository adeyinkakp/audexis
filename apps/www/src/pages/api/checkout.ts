import type { APIRoute } from "astro";
import { privateHeaders, sameOriginPost } from "../../lib/desktop-auth-protocol";
import { billingErrorResponse, startCheckout } from "../../lib/subscriptions";

export const POST: APIRoute = async ({ request, locals }) => {
  if (!sameOriginPost(request))
    return Response.json({ error: "Invalid request origin" }, { status: 403, headers: privateHeaders });
  if (!locals.user)
    return Response.json({ error: "Unauthorized" }, { status: 401, headers: privateHeaders });
  try {
    const result = await startCheckout(locals.user.id, new URL(request.url).origin);
    return Response.json(result, { headers: privateHeaders });
  } catch (error) {
    console.error("Could not start Stripe Checkout");
    return billingErrorResponse(error);
  }
};
