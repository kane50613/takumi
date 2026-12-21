import { fileURLToPath } from "node:url";
import { defineConfig } from "nitro";

const exportConditions = process.env.NITRO_EXPORT_CONDITIONS?.split(",");

export default defineConfig({
  serverDir: "./",
  compatibilityDate: "2025-10-30",
  alias: { "#app": fileURLToPath(new URL("../src/app.ts", import.meta.url)) },
  ...(exportConditions && { exportConditions }),
});
