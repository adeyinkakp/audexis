import { cloudAccess } from "../../../lib/billing-reconciliation";
import type { APIRoute } from "astro";
import { bearerToken, desktopCredential } from "../../../lib/desktop-auth";
import { privateHeaders } from "../../../lib/desktop-auth-protocol";

export const GET: APIRoute = async ({ request }) => {
  const token = bearerToken(request);
  const credential = token ? await desktopCredential(token) : null;
  if (!credential)
    return Response.json(
      { error: "Unauthorized" },
      { status: 401, headers: privateHeaders },
    );
  let active: boolean;
  try {
    active = await cloudAccess(credential.subscriber);
  } catch {
    return Response.json({ error: "billing_unavailable" }, { status: 503, headers: privateHeaders });
  }
  if (!active)
    return Response.json(
      { error: "subscription_required" },
      { status: 403, headers: privateHeaders },
    );
  return Response.json(
    { authenticated: true, user_id: credential.subscriber.id },
    { headers: privateHeaders },
  );
};
