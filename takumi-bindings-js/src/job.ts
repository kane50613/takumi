import { type Compressed, type Uncompressed, compress, decompress } from "./compression";
import { UrlBlockedError, type FetchOptions } from "./fetch";
import { fetchImages } from "./fetch/images";
import type { Fallback, FallbacksLoader } from "./fallbacks";
import {
  downloadStore,
  type Font,
  type FontBackend,
  type FontLoader,
  type FontRegistry,
  type ImageLoader,
  type ImageSource,
  type RegisteredFamilyLike,
  fontBytesOf,
  fontOptionsOf,
  resolveImageLoaders,
} from "./renderer";
import { assertStrict, codedError, type StrictOption } from "./error";
import type { CacheMode, Reported, TakumiWarning } from "./types";
import { messageOf, reporter } from "./warning";

type Awaitable<T> = T | Promise<T>;

/**
 * A font of a job's plan, described before its bytes arrive.
 *
 * @internal
 */
export type JobFont = {
  key: string;
  /** What overrides the file's own descriptors. */
  options?: {
    name?: string;
    weight?: number;
    style?: string;
    unicodeRange?: [number, number][];
    generic?: string;
  };
  /** Loaded with `cache: "none"`. */
  transient?: boolean;
  optional?: boolean;
};

/**
 * What a job reads its source with besides the source and its layout.
 *
 * @internal
 */
export type JobPlan = {
  fonts?: JobFont[];
  fontFamilies?: string[];
  graphemeImages?: { grapheme: string; src: string }[];
  fetch: boolean;
  fallbacks: boolean;
  imageCache?: CacheMode;
};

/**
 * What a job still lacks.
 *
 * @internal
 */
export type JobNeeds = {
  images?: string[];
  fontFiles?: string[];
  fonts?: number[];
  fallbacks?: Fallback[];
  /** The default font's bytes, which text no registered font draws falls back to. */
  defaultFont?: true;
  /** Data to decompress, in the order the answer's `decompressed` follows. */
  decompress?: Compressed[];
  /** Data to compress, in the order the answer's `compressed` follows. */
  compress?: Uncompressed[];
};

/** A blob holding a resource's bytes, why it failed, or neither when it is left out quietly. */
type Fetched = { blob?: number; error?: string };

/**
 * What the host fetched for the last {@link JobNeeds}.
 *
 * @internal
 */
export type JobAnswer = {
  images?: ({ url: string } & Fetched)[];
  fontFiles?: ({ url: string } & Fetched)[];
  fonts?: ({ index: number } & Fetched)[];
  fallbacks?: {
    fonts: ({ font: JobFont } & Fetched)[];
    images: { grapheme: string; src: string }[];
  };
  defaultFont?: Fetched;
  decompressed?: Fetched[];
  compressed?: Fetched[];
};

/**
 * What one step of a job gives: what it lacks, its output, or why it failed. A failure carries the
 * warnings the job gave before it.
 *
 * @internal
 */
export type JobOutcome =
  | { needs: JobNeeds }
  | { output: unknown; warnings: TakumiWarning[] }
  | { error: unknown; warnings: TakumiWarning[] };

/**
 * A backend's job operations.
 *
 * @internal
 */
export type JobEngine<TJob> = {
  step(
    job: TJob,
    answer: JobAnswer,
    blobs: Uint8Array[],
    signal?: AbortSignal,
  ): Awaitable<JobOutcome>;
  closeJob(job: TJob): void;
};

/**
 * Images for a render: entries to use as they are, and how to fetch the rest.
 */
export type RenderImagesInput =
  | ImageLoader[]
  | (Omit<FetchOptions, "signal"> & {
      /** Entries to use as they are; their URLs are not fetched. */
      sources?: ImageLoader[];
      /** Decode-cache default for every image; a source's own `cache` wins. */
      cache?: NonNullable<ImageLoader["cache"]>;
    });

/**
 * What a render takes on top of the layout options.
 *
 * @internal
 */
export type JobExtras = {
  fonts?: FontLoader[] | Promise<FontLoader[]>;
  images?: RenderImagesInput;
  signal?: AbortSignal;
  loadFallbacks?: FallbacksLoader;
  /** Rejects the render with a `TakumiError` when it gives a warning: any for `true`, or those whose code it lists. */
  strict?: StrictOption;
  /** Receives each warning the render gives, which then does not reach the logger. */
  onWarning?: (warning: TakumiWarning) => void;
  fontFamilies?: string[];
  graphemeImages?: Record<string, string>;
  /** Resolves a render to `{ output, warnings }` instead of its output alone. */
  report?: boolean;
};

/** {@link JobExtras} apart from the layout options of `T`. */
type SplitExtras<T> = { extras: JobExtras; layout: Omit<T, keyof JobExtras> };

/**
 * `options` split into its {@link JobExtras} and the layout options the binding takes, member by
 * member when `T` is a union, so the layout keeps its discriminants.
 *
 * @internal
 */
export function splitExtras<T extends JobExtras>(
  options: T,
): T extends unknown ? SplitExtras<T> : never;
export function splitExtras<T extends JobExtras>({
  fonts,
  images,
  signal,
  fontFamilies,
  loadFallbacks,
  graphemeImages,
  strict,
  onWarning,
  report: _report,
  ...layout
}: T): SplitExtras<T> {
  return {
    extras: {
      fonts,
      images,
      signal,
      fontFamilies,
      loadFallbacks,
      graphemeImages,
      strict,
      onWarning,
    },
    layout,
  };
}

/** The image each grapheme of `images` draws as, as a job reads them. */
function imagesOf(images: Record<string, string>): { grapheme: string; src: string }[] {
  return Object.entries(images).map(([grapheme, src]) => ({ grapheme, src }));
}

/** Adds `data` to `blobs`, returning its index. */
function blobOf(blobs: Uint8Array[], data: ArrayBuffer | Uint8Array): number {
  blobs.push(data instanceof Uint8Array ? data : new Uint8Array(data));

  return blobs.length - 1;
}

/** Runs `process` on each of `requests`, answered with the blob it gives or why it failed. */
async function processAll<T>(
  requests: T[],
  process: (request: T) => Promise<Uint8Array>,
  blobs: Uint8Array[],
): Promise<Fetched[]> {
  const settled = await Promise.allSettled(requests.map(process));

  return settled.map((result) =>
    result.status === "fulfilled"
      ? { blob: blobOf(blobs, result.value) }
      : { error: messageOf(result.reason) },
  );
}

/** A step that gives no more needs: the job's output, or why it failed. */
type Settled = Exclude<JobOutcome, { needs: JobNeeds }>;

/** Steps `job` from `first` until it gives its output or fails, answering each need with `answer`. */
async function settle<TJob>(
  engine: JobEngine<TJob>,
  job: TJob,
  first: [JobAnswer, Uint8Array[]],
  answer: (needs: JobNeeds) => Promise<[JobAnswer, Uint8Array[]]>,
  signal?: AbortSignal,
): Promise<Settled> {
  let next = first;

  for (;;) {
    const outcome = await engine.step(job, ...next, signal);

    if (!("needs" in outcome)) {
      return outcome;
    }

    next = await answer(outcome.needs);
  }
}

/**
 * Runs a job `begin` starts on `engine` to its output, fetching what each step needs. `begin`
 * takes the job's plan and the images the render provides.
 *
 * @internal
 */
export async function runJob<TFamily extends RegisteredFamilyLike, TJob, T>(
  registry: FontRegistry<TFamily>,
  extras: JobExtras,
  engine: JobEngine<TJob>,
  begin: (plan: JobPlan, images: ImageSource[]) => TJob,
  isOutput: (output: unknown) => output is T,
): Promise<Reported<T>> {
  const {
    fonts,
    fontFamilies,
    images = [],
    signal,
    loadFallbacks,
    graphemeImages,
    strict,
    onWarning,
  } = extras;
  const report = reporter(onWarning);

  signal?.throwIfAborted();

  const {
    sources = [],
    cache,
    ...fetchOptions
  } = Array.isArray(images) ? { sources: images } : images;
  const resolved = await Promise.all([fonts, resolveImageLoaders({ sources, cache })]).catch(
    (error: unknown) => {
      throw codedError(error);
    },
  );
  const [listed, provided] = resolved;

  signal?.throwIfAborted();

  const fetch = { ...fetchOptions, signal };
  const loaders = listed && registry.loaders(listed, fetch);
  const graphemes = { ...graphemeImages };
  const plan: JobPlan = {
    ...(loaders ? { fonts: loaders.map((loader) => registry.describe(loader)) } : {}),
    ...(fontFamilies ? { fontFamilies } : {}),
    ...(graphemeImages ? { graphemeImages: imagesOf(graphemeImages) } : {}),
    fetch: true,
    fallbacks: loadFallbacks !== undefined,
    ...(cache ? { imageCache: cache } : {}),
  };
  const all = [...(loaders ?? [])];
  /** The error of the first font that is not optional and failed to load, which the render rejects with. */
  let rejected: { error: unknown } | undefined;
  let job: TJob;

  try {
    job = begin(plan, provided);
  } catch (error) {
    throw codedError(error);
  }

  /** The bytes of the fonts `fonts` names, each as a blob or its failure. */
  const loadFonts = async <K>(
    fonts: { font: Exclude<FontLoader, string>; of: K }[],
    blobs: Uint8Array[],
  ): Promise<(K & Fetched)[]> => {
    const settled = await Promise.allSettled(fonts.map(({ font }) => registry.bytes(font)));

    return fonts.map(({ font, of }, index) => {
      const result = settled[index];

      if (result?.status === "fulfilled") {
        return { ...of, blob: blobOf(blobs, result.value) };
      }

      if (!registry.isOptional(font)) {
        rejected ??= { error: result?.reason };
      }

      return { ...of, error: messageOf(result?.reason) };
    });
  };

  /** Fetches `urls`, each answered with its blob, its failure, or neither when it is left out quietly. */
  const loadUrls = async (
    urls: string[],
    blobs: Uint8Array[],
    quiet: ReadonlySet<string>,
    missing: (url: string) => string | undefined,
  ): Promise<({ url: string } & Fetched)[]> => {
    const fetched = await fetchImages({
      ...fetchOptions,
      urls,
      store: downloadStore(fetchOptions.fetch),
      graphemeImages: quiet,
      signal,
    });
    // A URL `allowUrl` refuses rejects the render, as satori rejects one.
    const blocked = fetched.failed.find(({ error }) => error instanceof UrlBlockedError);

    if (blocked) {
      throw blocked.error;
    }

    const data = new Map(fetched.images.map(({ src, data }) => [src, data]));
    const errors = new Map(fetched.failed.map(({ src, error }) => [src, error]));

    return urls.map((url) => {
      const bytes = data.get(url);

      if (bytes !== undefined) {
        return { url, blob: blobOf(blobs, bytes) };
      }

      const error = errors.has(url) ? messageOf(errors.get(url)) : missing(url);

      return error === undefined ? { url } : { url, error };
    });
  };

  /** Fetches what `needs` asks for. */
  const answer = async (needs: JobNeeds): Promise<[JobAnswer, Uint8Array[]]> => {
    const blobs: Uint8Array[] = [];
    const fallbacks = needs.fallbacks && (await loadFallbacks?.(needs.fallbacks));

    signal?.throwIfAborted();

    const added = registry.loaders(
      (fallbacks ?? []).flatMap((asset) => (asset.type === "font" ? [asset.font] : [])),
      fetch,
    );
    const fallbackImages = Object.fromEntries(
      (fallbacks ?? []).flatMap((asset) =>
        asset.type === "image" ? [[asset.grapheme, asset.src]] : [],
      ),
    );

    Object.assign(graphemes, fallbackImages);
    all.push(...added);

    const quiet = new Set(Object.values(graphemes));
    const [images, fontFiles, fonts, addedFonts, defaultFont, decompressed, compressed] =
      await Promise.all([
        loadUrls(needs.images ?? [], blobs, quiet, () => undefined),
        loadUrls(
          needs.fontFiles ?? [],
          blobs,
          new Set(),
          (url) => `Fetching ${url} needs your own fetch`,
        ),
        loadFonts(
          (needs.fonts ?? []).flatMap((index) => {
            const font = all[index];

            return font ? [{ font, of: { index } }] : [];
          }),
          blobs,
        ),
        loadFonts(
          added.map((font) => ({ font, of: { font: registry.describe(font) } })),
          blobs,
        ),
        processAll(needs.defaultFont ? [true] : [], () => registry.defaultFont(), blobs),
        processAll(needs.decompress ?? [], decompress, blobs),
        processAll(needs.compress ?? [], compress, blobs),
      ]);

    signal?.throwIfAborted();

    return [
      {
        images,
        fontFiles,
        fonts,
        ...(defaultFont[0] ? { defaultFont: defaultFont[0] } : {}),
        decompressed,
        compressed,
        ...(fallbacks === undefined
          ? {}
          : { fallbacks: { fonts: addedFonts, images: imagesOf(fallbackImages) } }),
      },
      blobs,
    ];
  };

  try {
    const outcome = await settle(engine, job, [{}, []], answer, signal);

    if ("error" in outcome) {
      report(outcome.warnings);

      throw rejected ? rejected.error : outcome.error;
    }

    if (!isOutput(outcome.output)) {
      throw new TypeError("The binding answered a job with output of another kind");
    }

    report(outcome.warnings);
    assertStrict(outcome.warnings, strict);

    return { output: outcome.output, warnings: outcome.warnings };
  } catch (error) {
    throw codedError(error);
  } finally {
    engine.closeJob(job);
  }
}

/**
 * A backend that registers fonts through jobs, as the wasm bindings do.
 *
 * @internal
 */
export type FontJobEngine<TFamily extends RegisteredFamilyLike, TJob> = JobEngine<TJob> &
  Pick<FontBackend<TFamily>, "cachedFonts"> & {
    /** Starts a job that registers `font` once its first step hands it the bytes as font 0. */
    beginFont(font: JobFont): TJob;
  };

/**
 * The {@link FontBackend} of `engine`, registering each font through a job, which asks for the
 * fonts it cannot decompress itself to be decompressed. `defaultFont` gives the bytes of the font
 * a render falls back to, when the engine leaves it out of its binary.
 *
 * @internal
 */
export function jobFontBackend<TFamily extends RegisteredFamilyLike, TJob>(
  engine: FontJobEngine<TFamily, TJob>,
  defaultFont?: FontBackend<TFamily>["defaultFont"],
): FontBackend<TFamily> {
  return {
    defaultFont,
    registerFont: async (font: Font, key: string): Promise<TFamily[]> => {
      const data = fontBytesOf(font);
      const job = engine.beginFont({ key, options: fontOptionsOf(font) });

      try {
        const outcome = await settle(
          engine,
          job,
          [{ fonts: [{ index: 0, blob: 0 }] }, [data]],
          async (needs) => {
            const blobs: Uint8Array[] = [];
            const decompressed = await processAll(needs.decompress ?? [], decompress, blobs);

            return [{ decompressed }, blobs];
          },
        );

        if ("error" in outcome) {
          throw outcome.error;
        }

        if (!isFamilies<TFamily>(outcome.output)) {
          throw new TypeError("The binding answered a font registration with no families");
        }

        return outcome.output;
      } finally {
        engine.closeJob(job);
      }
    },
    cachedFonts: (key, pin) => engine.cachedFonts(key, pin),
  };
}

/** Whether `output` is the families a font registered. */
function isFamilies<TFamily>(output: unknown): output is TFamily[] {
  return Array.isArray(output);
}

/** Whether `output` is the bytes of an image. @internal */
export function isBytes(output: unknown): output is Uint8Array<ArrayBuffer> {
  return output instanceof Uint8Array;
}

/** Whether `output` is SVG text. @internal */
export function isText(output: unknown): output is string {
  return typeof output === "string";
}
