import { render, type RenderOptions } from "takumi-js";
import { Mark } from "../mark";

export const css = `
  .mark { grid-template-columns: 1fr 1fr }
  @media (min-aspect-ratio: 1/1) { .mark { grid-template-columns: repeat(3, 1fr) } }
  @media (min-aspect-ratio: 5/2) { .mark { grid-template-columns: repeat(6, 1fr) } }
  @media (max-aspect-ratio: 2/5) { .mark { grid-template-columns: 1fr } }
`;

export function LogoMark() {
  return <Mark word="TAKUMI" />;
}

export const draw = (options: RenderOptions) => render(<LogoMark />, { ...options, css });
