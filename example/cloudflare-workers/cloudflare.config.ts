import { defineConfig } from "cf/config";

export default defineConfig({
  worker: {
    name: "takumi-workers-example",
    entrypoint: "./src/index.tsx",
    compatibilityDate: "2025-10-30",
    observability: { enabled: true },
    domains: ["takumi-on-workers-example.kane.tw"],
  },
});
