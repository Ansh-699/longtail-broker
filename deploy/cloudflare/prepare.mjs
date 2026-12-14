// Builds the web app for devnet and lays its static export out as the files
// Cloudflare serves. Needs no key and no network. The program comes from
// wrangler.json, so the pages and the /rpc proxy cannot disagree about it.
//
//   NEXT_PUBLIC_AGENT_ADDRESS=<agent> NEXT_PUBLIC_HOUSE_ADDRESS=<house> node deploy/cloudflare/prepare.mjs
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

process.chdir(fileURLToPath(new URL(".", import.meta.url)));
const web = "../../web";
/** Orca's devnet test dollar, the quote token of the hosted program. Not Circle USDC. */
const DEV_USDC = "BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k";

const flags = {
  NEXT_PUBLIC_BROKER_PROGRAM_ID: JSON.parse(readFileSync("wrangler.json", "utf8")).vars.BROKER_PROGRAM_ID,
  NEXT_PUBLIC_AGENT_ADDRESS: process.env.NEXT_PUBLIC_AGENT_ADDRESS,
  NEXT_PUBLIC_HOUSE_ADDRESS: process.env.NEXT_PUBLIC_HOUSE_ADDRESS,
  NEXT_PUBLIC_USDC_MINT: process.env.NEXT_PUBLIC_USDC_MINT || DEV_USDC,
};
const unset = Object.keys(flags).filter(name => !/^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(flags[name] ?? ""));
if (unset.length) {
  console.error("Not an address: " + unset.join(", ") + ". The program is vars.BROKER_PROGRAM_ID in wrangler.json; the others are environment variables.");
  process.exit(1);
}

const next = createRequire(new URL(web + "/package.json", import.meta.url)).resolve("next/dist/bin/next");
const env = {
  PATH: process.env.PATH, HOME: process.env.HOME,
  NODE_OPTIONS: "--max-old-space-size=2400", NEXT_TELEMETRY_DISABLED: "1",
  ...flags, NEXT_PUBLIC_CLUSTER: "devnet", NEXT_PUBLIC_BROKER_SAME_ORIGIN: "1", NEXT_PUBLIC_PRIVY_APP_ID: "",
};
const started = Date.now();
execFileSync(process.execPath, [next, "build", "--webpack"], { env, cwd: web, stdio: "inherit" });
const out = web + "/out";
if (!existsSync(out + "/index.html") || statSync(out + "/index.html").mtimeMs < started) {
  throw Error("The web build wrote no static export to web/out (next.config.ts needs output: \"export\").");
}

rmSync("public", { recursive: true, force: true });
cpSync(out, "public", { recursive: true });
cpSync(web + "/app/type/OFL.txt", "public/Montserrat-OFL.txt");
cpSync("LICENSE", "public/LICENSE");
// Static files never pass through the Worker, so their headers are set here.
// The only two sources outside the site's own origin are Cloudflare Web
// Analytics: the zone adds its beacon script to every page, and a policy
// that blocks it logs an error in the console of every visitor. Why, and what
// to check after a deployment: README.md, "Content security policy".
writeFileSync("public/_headers", `/*
  Content-Security-Policy: default-src 'none'; script-src 'self' 'unsafe-inline' https://static.cloudflareinsights.com; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self' https://cloudflareinsights.com; frame-ancestors 'none'; base-uri 'none'; form-action 'none'
  X-Content-Type-Options: nosniff
  Referrer-Policy: no-referrer
/_next/static/*
  Cache-Control: public, max-age=31536000, immutable
`);

let files = 0;
try {
  const PAGES = ["index", "new", "plan", "m", "m/report"];
  for (const page of PAGES) {
    if (!existsSync(`public/${page}.html`) && !existsSync(`public/${page}/index.html`)) throw Error("The export has no page " + page);
  }
  let program = false;
  for (const path of readdirSync("public", { recursive: true })) {
    if (!/\.(js|html|css|txt|json)$/.test(path)) continue;
    const text = readFileSync("public/" + path, "utf8");
    files++;
    program ||= text.includes(flags.NEXT_PUBLIC_BROKER_PROGRAM_ID);
    // Nothing of the old simulator may ship.
    const simulator = /rehearsal|Simulate a sale|FIXT/.exec(text);
    if (simulator) throw Error(`"${simulator[0]}" in ${path}: the simulator is still in the build`);
    if (/127\.0\.0\.1:|BEGIN [A-Z ]*PRIVATE KEY-----|CG-[a-zA-Z0-9]{20,}|PRIVY_APP_SECRET|COINGECKO_API_KEY|pro-api\.coingecko\.com/.test(text)) {
      throw Error("Unexpected local configuration in " + path);
    }
  }
  if (!program) throw Error("No built file names the program: the build flags did not reach the pages");
} catch (error) {
  // A build that failed a check must not be left where `wrangler deploy` would pick it up.
  rmSync("public", { recursive: true, force: true });
  throw error;
}
console.log(`Packaged ${files} text files for devnet program ${flags.NEXT_PUBLIC_BROKER_PROGRAM_ID}.`);
