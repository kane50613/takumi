import { ImageResponse } from "takumi-js/wasm/response";
import DocsTemplate from "../../../docs/app/registry/image/docs";

export default {
  fetch(request) {
    const { pathname, searchParams } = new URL(request.url);

    if (pathname === "/favicon.ico") {
      return new Response(null, { status: 204 });
    }

    const name = searchParams.get("name") || "Wizard";

    return new ImageResponse(
      <DocsTemplate
        title={`Hello, ${name}`}
        description="This is an example of rendering on Cloudflare Workers!"
        icon={<img tw="w-16" src="https://takumi.kane.tw/logo.svg" alt="Logo" />}
        site="Takumi"
        primaryColor="#F48120"
        primaryTextColor="#fff"
      />,
      { width: 1200, height: 630 },
    );
  },
} satisfies ExportedHandler<Env>;
