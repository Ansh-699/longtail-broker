import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // The program's client lives beside the app, in ../clients/broker.
  experimental: { externalDir: true },
};

export default nextConfig;
