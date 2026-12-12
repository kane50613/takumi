import { render } from "takumi-js";
import { pngResponse, size, square } from "./app";

export async function handle(): Promise<Response> {
  return pngResponse(await render(square, size));
}
