// Broker practice site. No credentials, network forwarding, custody or transaction methods.
import { fixture, routesFor } from "./sample.mjs";

const { mandate, listing } = fixture.pdas;
const sample = "/m/" + mandate;
const pages = new Map([
  ["/", "home"], ["/new", "new"], ["/m/practice", "practice"],
  ["/m/practice/report", "practice-report"], [sample, "mandate"], [sample + "/report", "report"],
]);
const csp = "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
const headers = {
  "Cache-Control": "no-store, no-transform",
  "Content-Security-Policy": csp,
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "no-referrer",
};
const empty = status => new Response(null, {status, headers});
const json = (value, status = 200) => Response.json(value, {status, headers});

// Keep the synthetic account timestamps relative to the visit.
function account(key, now) {
  if (key !== mandate && key !== listing) return null;
  const [sample, layout, fields] = key === mandate
    ? ["mandate", "Mandate", {expiry: now + 259200, created_at: now - 86400, last_slice_at: now - 7200}]
    : ["listingSettled", "Listing", {deadline: now - 21600, reveal_until: now - 21600, committed_at: 0}];
  const data = Uint8Array.from(fixture.samples[sample].match(/../g), x => parseInt(x, 16));
  const view = new DataView(data.buffer);
  for (const [field, value] of Object.entries(fields)) {
    view.setBigInt64(fixture.offsets[layout][field], BigInt(value), true);
  }
  return {data: [btoa(String.fromCharCode(...data)), "base64"], executable: false, lamports: 2000000,
    owner: fixture.programId, rentEpoch: 0, space: data.byteLength};
}

async function rpc(request, now) {
  const max = 8192;
  if (Number(request.headers.get("content-length")) > max) return empty(413);
  let body;
  try {
    const data = new Uint8Array(max);
    let size = 0;
    for await (const chunk of request.body) {
      if (size + chunk.length > max) return empty(413);
      data.set(chunk, size);
      size += chunk.length;
    }
    body = JSON.parse(new TextDecoder().decode(data.subarray(0, size)));
  } catch {
    return json({jsonrpc: "2.0", id: null, error: {code: -32700, message: "Invalid JSON"}}, 400);
  }
  const id = ["string","number"].includes(typeof body?.id) ? body.id : null;
  const error = (code, message) => json({jsonrpc: "2.0", id, error: {code, message}});
  const result = value => json({jsonrpc: "2.0", id, result: {context: {slot: 1}, value}});
  if (body?.jsonrpc !== "2.0" || typeof body.method !== "string") return error(-32600, "Invalid request");
  const arg = Array.isArray(body.params) ? body.params[0] : null;
  const key = value => typeof value === "string" && value.length <= 44;
  switch (body.method) {
    case "getMultipleAccounts":
      if (!Array.isArray(arg) || arg.length > 100 || !arg.every(key)) return error(-32602, "Invalid account list");
      return result(arg.map(k => account(k, now)));
    case "getAccountInfo":
      return key(arg) ? result(account(arg, now)) : error(-32602, "Invalid account");
    case "getProgramAccounts":
      return json({jsonrpc:"2.0", id, result: arg === fixture.programId ? [{pubkey: mandate, account: account(mandate, now)}] : []});
    default:
      return error(-32601, "This practice site only supports sample account reads");
  }
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const path = url.pathname.replace(/\/+$/, "") || "/";
    const now = Math.floor(Date.now() / 1000);
    if (path === "/rpc") return request.method === "POST" ? rpc(request, now) : empty(405);
    if (request.method !== "GET" && request.method !== "HEAD") return empty(405);
    if (path.startsWith("/v1/")) {
      const data = routesFor(now)[path];
      return data ? json(data) : json({error: "Sample not found"}, 404);
    }
    if (path === "/favicon.ico") return empty(204);
    if (path.startsWith("/_next/static/") || path === "/LICENSE" || path === "/Montserrat-OFL.txt") {
      return env.ASSETS.fetch(request);
    }
    const name = pages.get(path);
    if (!name) return empty(404);
    if (request.headers.has("next-router-segment-prefetch")) return empty(204);
    const rsc = request.headers.get("rsc") === "1";
    const asset = new URL("/pages/" + name + (rsc ? ".rsc" : ".html"), url);
    const page = await env.ASSETS.fetch(asset);
    if (page.status !== 200) return empty(500);
    return new Response(request.method === "HEAD" ? null : page.body, {
      headers: {...headers, Vary: "RSC", "Content-Type": (rsc ? "text/x-component" : "text/html") + "; charset=utf-8"},
    });
  },
};
