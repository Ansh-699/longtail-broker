/**
 * Who is asking. The agent presents the service token; a person presents
 * the access token Privy issued at login, an ES256 JWT checked against the
 * app's verification key.
 */

const encoder = new TextEncoder();

/** Compares every byte whatever the first difference is. An unset secret matches nothing. */
export function sameSecret(presented: string | null | undefined, secret: string | undefined): boolean {
  if (!presented || !secret || presented.length !== secret.length) return false;
  let diff = 0;
  for (let i = 0; i < secret.length; i++) diff |= presented.charCodeAt(i) ^ secret.charCodeAt(i);
  return diff === 0;
}

function base64url(text: string): Uint8Array {
  const padded = text.replace(/-/g, "+").replace(/_/g, "/").padEnd(Math.ceil(text.length / 4) * 4, "=");
  return Uint8Array.from(atob(padded), (c) => c.charCodeAt(0));
}

/** The DER bytes of a PEM public key (`-----BEGIN PUBLIC KEY-----`). */
function pemBytes(pem: string): Uint8Array {
  const body = pem.replace(/-----[A-Z ]+-----/g, "").replace(/\s+/g, "");
  return Uint8Array.from(atob(body), (c) => c.charCodeAt(0));
}

export interface PrivyClaims {
  /** The Privy user id (`did:privy:...`). */
  sub: string;
  exp: number;
}

/**
 * The claims of a Privy access token, or `null` when it is not one this app
 * issued: a bad signature, another app, expired, or not a token at all.
 */
export async function verifyPrivyToken(token: string, verificationKeyPem: string, appId: string, nowSeconds: number): Promise<PrivyClaims | null> {
  try {
    const [header, payload, signature, extra] = token.split(".");
    if (!header || !payload || !signature || extra !== undefined) return null;
    if (JSON.parse(new TextDecoder().decode(base64url(header))).alg !== "ES256") return null;
    const key = await crypto.subtle.importKey("spki", pemBytes(verificationKeyPem), { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
    const valid = await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, key, base64url(signature), encoder.encode(`${header}.${payload}`));
    if (!valid) return null;
    const claims = JSON.parse(new TextDecoder().decode(base64url(payload)));
    const audience = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
    if (claims.iss !== "privy.io" || !appId || !audience.includes(appId)) return null;
    if (typeof claims.exp !== "number" || claims.exp <= nowSeconds || typeof claims.sub !== "string") return null;
    return { sub: claims.sub, exp: claims.exp };
  } catch {
    return null;
  }
}
