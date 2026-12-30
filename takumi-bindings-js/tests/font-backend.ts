import { type Mock, mock } from "bun:test";
import { FontRegistry } from "../src/renderer";
import type { Font } from "../src/renderer";

/** A backend that holds each font under its key until a test drops it, as a renderer past its budget would. */
type HeldFamily = { name: string };

export const fontBackend = (): {
  held: Map<string, HeldFamily[]>;
  files: Set<string>;
  /** The leases open now. */
  leases: Set<number>;
  backend: {
    hashFont: Mock<(data: Uint8Array) => string>;
    registerFont: Mock<(font: Font, key: string) => HeldFamily[]>;
    cacheFont: Mock<(font: Font, key: string, _lease: number) => HeldFamily[]>;
    cachedFonts: Mock<(key: string, _pin: boolean, _lease?: number) => HeldFamily[] | undefined>;
    cacheFontFile: Mock<(url: string, _data: ArrayBuffer | Uint8Array, _lease: number) => void>;
    cachedFontFile: Mock<(url: string, _lease: number) => boolean>;
    nextFontFiles: Mock<(lease: number, failed: string[]) => string[]>;
    leaseFonts: Mock<() => number>;
    releaseFonts: Mock<(lease: number) => void>;
    dropFonts: Mock<(keys: string[]) => string[]>;
  };
  fonts: FontRegistry<HeldFamily>;
} => {
  const held = new Map<string, HeldFamily[]>();
  const load = (font: Font, key: string) => {
    const families = [{ name: "name" in font && font.name ? font.name : "Fam" }];

    held.set(key, families);

    return families;
  };
  const files = new Set<string>();
  const leases = new Set<number>();
  let next = 0;
  const backend = {
    hashFont: mock((data: Uint8Array) => Bun.hash.xxHash3(data).toString(16)),
    registerFont: mock(load),
    cacheFont: mock((font: Font, key: string, _lease: number) => load(font, key)),
    cachedFonts: mock((key: string, _pin: boolean, _lease?: number) => held.get(key)),
    cacheFontFile: mock((url: string, _data: ArrayBuffer | Uint8Array, _lease: number) => {
      files.add(url);
    }),
    cachedFontFile: mock((url: string, _lease: number) => files.has(url)),
    nextFontFiles: mock((_lease: number, _failed: string[]): string[] => []),
    leaseFonts: mock(() => {
      leases.add(++next);

      return next;
    }),
    releaseFonts: mock((lease: number) => {
      leases.delete(lease);
    }),
    // A held key leased by an open render stays, as the backend keeps a file a render leases.
    dropFonts: mock((keys: string[]) => {
      const dropped = leases.size > 0 ? [] : keys;

      for (const key of dropped) {
        held.delete(key);
      }

      return dropped;
    }),
  };

  return { held, files, leases, backend, fonts: new FontRegistry(backend) };
};
