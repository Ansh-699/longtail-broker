import { resolve } from "node:path";
import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  agentRules: false,
  // Plain files in `out/`: the Worker serves them as assets and runs only for /rpc and /v1.
  output: "export",
  outputFileTracingRoot: resolve(process.cwd(), ".."),
  // The program's client lives beside the app, in ../clients/broker.
  experimental: { cpus: 2, externalDir: true },
};

export default nextConfig;
