import { describe, expect, mock, test } from "bun:test";
import { type Font, type FontBackend, FontRegistry } from "../src/renderer";

type Family = { name: string };

/** A backend that holds each registered font under its key until a test clears `held`. */
const fontBackend = () => {
  const held = new Map<string, Family[]>();
  const registerFont = mock((font: Font, key: string) => {
    const families = [{ name: "name" in font && font.name ? font.name : "Fam" }];

    held.set(key, families);

    return families;
  });
  const cachedFonts = mock((key: string, _pin: boolean) => held.get(key));
  const backend: FontBackend<Family> = { registerFont, cachedFonts };

  return { held, registerFont, cachedFonts, fonts: new FontRegistry(backend) };
};

const font = (name: string) => ({ name, data: mock(() => new Uint8Array([1, 2, 3])) });

describe("FontRegistry", () => {
  test("loads a font the backend holds only once", async () => {
    const { registerFont, fonts } = fontBackend();
    const inter = font("Inter");

    await fonts.register(inter);
    await fonts.register(inter);

    expect(inter.data).toHaveBeenCalledTimes(1);
    expect(registerFont).toHaveBeenCalledTimes(1);
  });

  test("loads a font once for registrations that ask at the same time", async () => {
    const { registerFont, fonts } = fontBackend();
    const inter = font("Inter");

    await Promise.all([fonts.register(inter), fonts.register(inter)]);

    expect(registerFont).toHaveBeenCalledTimes(1);
  });

  test("loads a font again once the backend released it", async () => {
    const { held, registerFont, fonts } = fontBackend();
    const inter = font("Inter");

    await fonts.register(inter);
    held.clear();
    await fonts.register(inter);

    expect(registerFont).toHaveBeenCalledTimes(2);
  });

  test("pins a font a second registration asks for while the first loads it", async () => {
    const { cachedFonts, fonts } = fontBackend();
    const inter = font("Inter");

    await Promise.all([fonts.register(inter), fonts.register(inter)]);

    expect(cachedFonts.mock.calls.filter(([, pin]) => pin).map(([key, pin]) => [key, pin])).toEqual(
      [
        ["Inter::::", true],
        ["Inter::::", true],
        ["Inter::::", true],
      ],
    );
  });

  test("registers a font again when the backend released it while a second registration waited", async () => {
    const { registerFont, cachedFonts, fonts } = fontBackend();
    const inter = font("Inter");

    cachedFonts.mockImplementation(() => undefined);
    await Promise.all([fonts.register(inter), fonts.register(inter)]);

    expect(registerFont).toHaveBeenCalledTimes(2);
  });

  test("keys a buffer by its bytes", async () => {
    const { registerFont, fonts } = fontBackend();
    const buffer = new Uint8Array([1]);

    await fonts.register(buffer);
    await fonts.register(buffer);
    await fonts.register(new Uint8Array([1]));
    await fonts.register(new Uint8Array([2]).buffer);

    expect(registerFont).toHaveBeenCalledTimes(2);
  });

  test("registers one buffer again under another family, weight, style or unicodeRange", async () => {
    const { registerFont, fonts } = fontBackend();
    const data = new Uint8Array([1]);

    await fonts.register({ name: "Alpha", data });
    await fonts.register({ name: "Beta", data });
    await fonts.register({ name: "Beta", data, weight: 700 });
    await fonts.register({ name: "Beta", data, style: "italic" });
    await fonts.register({ name: "Beta", data, unicodeRange: [[0x41, 0x5a]] });
    await fonts.register({ name: "Beta", data, unicodeRange: [[0x41, 0x5a]] });

    expect(registerFont.mock.calls.map(([font]) => ("name" in font ? font.name : ""))).toEqual([
      "Alpha",
      "Beta",
      "Beta",
      "Beta",
      "Beta",
    ]);
  });

  test("keys a lazy font by its unicodeRange", async () => {
    const { registerFont, fonts } = fontBackend();

    await fonts.register({ ...font("Inter"), unicodeRange: [[0x00, 0x7f]] });
    await fonts.register({ ...font("Inter"), unicodeRange: [[0x400, 0x4ff]] });

    expect(registerFont).toHaveBeenCalledTimes(2);
  });
});
