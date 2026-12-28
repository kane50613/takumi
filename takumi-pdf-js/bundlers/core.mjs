// Turbopack fails to bundle a `.node` file, so Next.js leaves this import to the server. A tool that
// only traces the package follows the other one.
export const core = () =>
  process.env.NEXT_RUNTIME
    ? import(/* webpackIgnore: true */ /* turbopackIgnore: true */ "@takumi-rs/core")
    : import("@takumi-rs/core");
