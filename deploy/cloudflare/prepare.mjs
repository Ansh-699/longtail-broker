// Input: unpack the verified releases/broker-fixture.zip into broker-fixture/.
import { cpSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import source from "./broker-fixture/clients/broker/fixtures/broker.json" with { type: "json" };
const fixture = {
  programId: source.programId,
  pdas: { mandate: source.pdas.mandate, listing: source.pdas.listing },
  mint: source.inputs.mint,
  samples: { mandate: source.samples.mandate.hex, listingSettled: source.samples.listingSettled.hex },
  offsets: { Mandate: source.layouts.Mandate.fields, Listing: source.layouts.Listing.fields }
};
const original = readFileSync("broker-fixture/scripts/fixture-server.mjs", "utf8");
const data = original.slice(original.indexOf("// Invented market"), original.indexOf("createServer(async"));
if (!data.includes("const routes =")) throw Error("Check the new fixture format");
writeFileSync("sample.mjs", [
  "// Generated from Broker’s LiteSVM fixture by prepare.mjs. All market data is synthetic.",
  "export const fixture = " + JSON.stringify(fixture, null, 2) + ";",
  "export function routesFor(now) {",
  "  const MINT = fixture.mint, mandate = fixture.pdas.mandate;",
  "  const ATTRIBUTION = 'Simulated market data for practice only.';",
  data.trim().split("\n").map(line => line ? "  " + line : "").join("\n"),
  "  return routes;",
  "}", ""
].join("\n"));
cpSync("broker-fixture/static", "public/_next/static", { recursive: true });
cpSync("broker-fixture/pages", "public/pages", { recursive: true });
for (const name of ["LICENSE", "Montserrat-OFL.txt"]) cpSync("broker-fixture/" + name, "public/" + name);
let replaced = 0;
for (const path of readdirSync("public", { recursive: true })) {
  const file = "public/" + path;
  if (!/\.(?:js|html|rsc)$/.test(file)) continue;
  const chunk = readFileSync(file, 'utf8');
  if (chunk.includes('127.0.0.1:17888')) replaced++;
  const rewritten = chunk.replaceAll("Local demo", "Simulation")
    .replaceAll('"http://127.0.0.1:17888/rpc"', '(globalThis.location.origin+"/rpc")')
    .replaceAll('"http://127.0.0.1:17888"', "globalThis.location.origin");
  if (rewritten.includes('127.0.0.1:17888')) throw Error("Endpoint remains in " + file);
  if (rewritten !== chunk) writeFileSync(file, rewritten);
}
if (!replaced) throw Error("Check the fixture endpoints");
