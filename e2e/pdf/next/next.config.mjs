import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));

export default {
  output: "standalone",
  serverExternalPackages: process.env.TAKUMI_PDF_EXTERNAL ? ["takumi-pdf"] : [],
  outputFileTracingRoot: root,
  turbopack: { root },
};
