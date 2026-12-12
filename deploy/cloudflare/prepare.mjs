// Build the checked-out web app and record the six public pages for the
// read-only Worker. No RPC, credentials or prebuilt archives are needed.
import { spawn, execFileSync } from "node:child_process";
import { cpSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import source from "../../clients/broker/fixtures/broker.json" with { type: "json" };

process.chdir(fileURLToPath(new URL(".", import.meta.url)));
const web = "../../web";
const next = createRequire(new URL("../../web/package.json", import.meta.url)).resolve("next/dist/bin/next");
const env = {
  PATH: process.env.PATH, HOME: process.env.HOME,
  NODE_OPTIONS: "--max-old-space-size=2400", NEXT_TELEMETRY_DISABLED: "1",
  NEXT_PUBLIC_BROKER_REHEARSAL: "1", NEXT_PUBLIC_BROKER_SAME_ORIGIN: "1",
  NEXT_PUBLIC_WORKER_URL: "https://sample.invalid",
  NEXT_PUBLIC_L1_RPC_URL: "https://sample.invalid/rpc",
  NEXT_PUBLIC_BROKER_PROGRAM_ID: source.programId,
  NEXT_PUBLIC_USDC_MINT: source.inputs.usdcMint,
  NEXT_PUBLIC_AGENT_ADDRESS: "8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe",
  NEXT_PUBLIC_SAMPLE_MANDATE: source.pdas.mandate,
  NEXT_PUBLIC_PRIVY_APP_ID: "", NEXT_PUBLIC_CLUSTER: "localnet",
};
execFileSync(process.execPath, [next, "build", "--webpack"], { env, cwd: web, stdio: "inherit" });

const fixture = {
  programId: source.programId,
  pdas: { mandate: source.pdas.mandate, listing: source.pdas.listing },
  mint: source.inputs.mint,
  samples: { mandate: source.samples.mandate.hex, listingSettled: source.samples.listingSettled.hex },
  offsets: { Mandate: source.layouts.Mandate.fields, Listing: source.layouts.Listing.fields }
};
const original = readFileSync("../../scripts/fixture-server.mjs", "utf8");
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

const sample = "/m/" + fixture.pdas.mandate;
const pages = new Map([
  ["/", "home"], ["/new", "new"], ["/m/practice", "practice"],
  ["/m/practice/report", "practice-report"], [sample, "mandate"], [sample + "/report", "report"],
]);
const host = "127.0.0.1";
const port = "17886";
const server = spawn(process.execPath, [next, "start", "-H", host, "-p", port], {
  cwd: web, env, stdio: ["ignore", "pipe", "inherit"],
});
const exit = once(server, "exit");
try {
  await new Promise((resolve, reject) => {
    const timeout = setTimeout(() => reject(Error("Next startup timed out")), 30_000);
    server.stdout.on("data", data => {
      process.stdout.write(data);
      if (/Ready in/i.test(data)) {
        clearTimeout(timeout);
        resolve();
      }
    });
    exit.then(() => { clearTimeout(timeout); reject(Error("Next exited early")); });
  });
  rmSync("public", {recursive:true, force:true});
  mkdirSync("public/pages", {recursive:true});
  cpSync(web + "/.next/static", "public/_next/static", { recursive: true });
  cpSync(web + "/app/type/OFL.txt", "public/Montserrat-OFL.txt");
  cpSync("LICENSE", "public/LICENSE");
  for (const [path, name] of pages) {
    for (const ext of ["html", "rsc"]) {
      const rsc = ext === "rsc";
      const res = await fetch(`http://${host}:${port}${path}${rsc ? "?_rsc" : ""}`, {
        headers: rsc ? {RSC: "1"} : {},
      });
      const page = await res.text();
      if (!res.ok || !res.headers.get("content-type")?.startsWith(rsc ? "text/x-component" : "text/html")
          || page.length < 1200 || (!rsc && !page.includes("Simulation"))) {
        throw Error("Unexpected " + ext + " response at " + path);
      }
      writeFileSync("public/pages/" + name + "." + ext, page);
    }
  }
  for (const path of readdirSync("public", {recursive:true})) {
    if (!/\.(js|html|rsc|css)$/.test(path)) continue;
    if (/127\.0\.0\.1:|BEGIN [A-Z ]*PRIVATE KEY-----|CG-[a-zA-Z0-9]{20,}|PRIVY_APP_SECRET/.test(readFileSync("public/" + path, "utf8"))) {
      throw Error("Unexpected local configuration in " + path);
    }
  }
  console.log("Packaged six simulation routes from the current web build.");
} finally {
  server.kill();
  await exit;
}
