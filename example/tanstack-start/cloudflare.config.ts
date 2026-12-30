export default {
  worker: {
    name: "takumi-tanstack-start-workers",
    entrypoint: "@tanstack/react-start/server-entry",
    compatibilityDate: "2026-03-17",
    compatibilityFlags: ["nodejs_compat"],
    observability: { enabled: true },
  },
};
