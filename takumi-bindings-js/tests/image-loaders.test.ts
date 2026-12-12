import { expect, test } from "bun:test";
import { resolveImageLoaders } from "../src/renderer";

class Pixels {
  readonly #data = new Uint8Array(4);

  get width() {
    return 1;
  }

  get height() {
    return 1;
  }

  get data() {
    return this.#data;
  }

  get premultiplied() {
    return true;
  }
}

test("keeps the fields of raw pixels its getters hold", async () => {
  const [entry] = await resolveImageLoaders([{ src: "pixels", data: new Pixels() }]);

  expect(entry?.data).toEqual({
    width: 1,
    height: 1,
    data: new Uint8Array(4),
    premultiplied: true,
  });
});
