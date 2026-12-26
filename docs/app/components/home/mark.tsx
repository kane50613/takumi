import { render, type RenderOptions } from "takumi-js";
import { Mark } from "../mark";

export const draw = (columns: number, options: RenderOptions) =>
  render(<Mark columns={columns} />, options);
