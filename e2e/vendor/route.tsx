import { ImageResponse } from "takumi-js/response";

export function GET(request: Request): Response {
  return new ImageResponse(
    <div tw="flex bg-blue-700 text-white">
      <img width={40} height={40} src="https://example.invalid/logo.png" />
      {new URL(request.url).searchParams.get("title")}
    </div>,
    { width: 240, height: 80 },
  );
}
