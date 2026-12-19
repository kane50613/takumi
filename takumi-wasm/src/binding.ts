import type { FontRegistry } from "@takumi-rs/bindings-js";
import type { RegisteredFamily, Renderer as RendererBinding } from "../pkg/takumi_wasm";

/** The wasm-bindgen renderer behind a `Renderer`, and the registry that loads its fonts. */
export type Binding = { inner: RendererBinding; fonts: FontRegistry<RegisteredFamily> };

const bindings = new WeakMap<object, Binding>();

/** Records the binding behind `renderer`, which the PDF and paint entries render on. */
export function bind(renderer: object, binding: Binding): void {
  bindings.set(renderer, binding);
}

/** The binding behind `renderer`, which has to come from this package's `Renderer`. */
export function bindingOf(renderer: object): Binding {
  const binding = bindings.get(renderer);

  if (!binding) {
    throw new TypeError("Pass a Renderer that @takumi-rs/wasm created");
  }

  return binding;
}
