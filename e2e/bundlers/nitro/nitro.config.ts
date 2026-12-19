import { fileURLToPath } from "node:url";
import { defineConfig } from "nitro";

const exportConditions = process.env.NITRO_EXPORT_CONDITIONS?.split(",");
// A Worker renders with `takumi-js/wasm`, and the Node and Bun presets with `takumi-js`.
const app = process.env.NITRO_PRESET?.startsWith("cloudflare") ? "wasm-app" : "native-app";

export default defineConfig({
  serverDir: "./",
  compatibilityDate: "2025-10-30",
  alias: { "#app": fileURLToPath(new URL(`../src/${app}.ts`, import.meta.url)) },
  ...(exportConditions && { exportConditions }),
});
