import { render } from "takumi-pdf";

export async function handle(): Promise<Response> {
  const pdf = await render({
    tag: "div",
    style: "width: 200px; height: 100px; background-color: #F48120",
  });

  return new Response(pdf, { headers: { "content-type": "application/pdf" } });
}
