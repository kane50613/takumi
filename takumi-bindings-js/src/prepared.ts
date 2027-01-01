import type { FetchOptions, ImageFetchCache, TakumiWarning } from "@takumi-rs/helpers";
import {
  DownloadTotal,
  type FailedImage,
  fetchImages,
  fetchImagesSettled,
} from "@takumi-rs/helpers/renderer";
import type { Fallback, FallbackAsset, FallbacksLoader } from "./fallbacks";
import {
  type Awaitable,
  downloadStore,
  type FontDetails,
  type FontFetch,
  type FontLoad,
  type FontLoader,
  type FontRegistry,
  type FontScope,
  fontScope,
  type ImageLoader,
  type ImageSource,
  type RegisteredFamilyLike,
  type ResolvedResources,
  resolveImageLoaders,
} from "./renderer";
import { bindingWarnings, warn, type WarningOptions, warnOption, warnUndrawn } from "./warning";

/**
 * Images for {@link Prepared}: entries to use as they are, and how to fetch the rest.
 *
 * @internal
 */
export type PrepareImagesInput =
  | ImageLoader[]
  | (Omit<FetchOptions, "signal"> & {
      /** Entries to use as they are; their URLs are not fetched. */
      sources?: ImageLoader[];
      /** @deprecated A render without its own `fetch` keeps its downloads in a store the renderers share. When set, it keeps the images and `@font-face` files this render downloads instead. */
      fetchCache?: ImageFetchCache;
      /** Decode-cache default for every image; a source's own `cache` wins. */
      cache?: NonNullable<ImageLoader["cache"]>;
      /** Throw on any fetch failure; if `false`, failed images are left out. @default true */
      throwOnError?: boolean;
    });

/**
 * What `prepare` takes on top of the layout options.
 *
 * @internal
 */
export type PrepareExtras = WarningOptions & {
  fonts?: FontLoader[] | Promise<FontLoader[]>;
  images?: PrepareImagesInput;
  signal?: AbortSignal;
  loadFallbacks?: FallbacksLoader;
  /** @deprecated Use `loadFallbacks`. */
  loadFallbackFonts?: FallbackFontsLoader;
};

/**
 * What a render reads its source with: {@link PrepareExtras}, the fallback `fontFamilies`, and the
 * `graphemeImages` the hook adds to.
 *
 * @internal
 */
export type SourceExtras = PrepareExtras & {
  fontFamilies?: string[];
  graphemeImages?: Record<string, string>;
};

/** {@link SourceExtras} apart from the layout options of `T`. */
type SplitExtras<T> = { extras: SourceExtras; layout: Omit<T, keyof SourceExtras> };

/**
 * `options` split into its {@link SourceExtras} and the layout options the binding takes, member by
 * member when `T` is a union, so the layout keeps its discriminants.
 *
 * @internal
 */
export function splitExtras<T extends SourceExtras>(
  options: T,
): T extends unknown ? SplitExtras<T> : never;
export function splitExtras<T extends SourceExtras>({
  fonts,
  images,
  signal,
  onWarning,
  fontFamilies,
  loadFallbacks,
  loadFallbackFonts,
  graphemeImages,
  ...layout
}: T): SplitExtras<T> {
  return {
    extras: {
      fonts,
      images,
      signal,
      onWarning,
      fontFamilies,
      loadFallbacks,
      loadFallbackFonts,
      graphemeImages,
    },
    layout,
  };
}

/**
 * Returns fonts for the characters no font of a render draws, which then load as part of its `fonts`.
 *
 * @deprecated Use {@link FallbacksLoader}.
 */
export type FallbackFontsLoader = (characters: string[]) => Awaitable<FontLoader[] | undefined>;

/** What a render reads from a source before it lays it out: the images it draws, the ids of the listed fonts it loads, the `@font-face` files it loads, the loaded ones it draws with, and what no font provides. */
type SourceNeeds = {
  images: string[];
  fonts: number[];
  fontFiles?: string[];
  fontFileSources?: string[][];
  moreFontFiles?: boolean;
  loadedFontFiles?: string[];
  missingCharacters?: string[];
  fallbacks?: Fallback[];
  unresolvedFamilies?: string[];
};

/**
 * A font of a render's `fonts` list, described before its bytes arrive.
 *
 * @internal
 */
export type ListedFont = Pick<FontDetails, "name" | "weight" | "style" | "unicodeRange"> & {
  key: string;
};

/**
 * What a needs pass reads a source with besides its layout.
 *
 * @internal
 */
export type NeedsRequest = ReturnType<typeof bindingWarnings> & {
  /** The images a render will draw, whose SVG `text` elements count too. */
  images?: ImageSource[];
  /** The render's `fonts` list, whose ids it reports when the render loads them. */
  fonts?: ListedFont[];
  /** The font stack the render falls back through, or by default the one `fonts` describes. */
  fontFamilies?: string[];
  /** The fonts the render lists, and the `@font-face` files and optional fonts that failed, so their rules move on to their next `src`. */
  fontScope: FontScope;
  /** The image `src` each cluster draws as: the render's own and the hook's, without the ones that failed to fetch. */
  graphemeImages?: Record<string, string>;
};

/**
 * Reads what a source needs after the cascade.
 *
 * @internal
 */
export type SourceReader = (
  request: NeedsRequest,
  signal: AbortSignal | undefined,
) => Awaitable<SourceNeeds>;

/**
 * The options and listed fonts a binding's `needs` takes for `request` on top of `layout`.
 *
 * @internal
 */
export function needsArgs<TLayout>(
  layout: TLayout,
  { fonts, ...request }: NeedsRequest,
): [TLayout & Omit<NeedsRequest, "fonts">, ListedFont[] | undefined] {
  return [{ ...layout, ...request }, fonts];
}

type PreparedState<TSource, TLayout> = {
  source: TSource;
  layout: TLayout;
  fonts: FontLoader[] | undefined;
  /** `fonts` came from `loadFallbackFonts` alone, so they join the registered fallback chain. */
  implicitFamilies: boolean;
  /** `fonts` and every listed font a read loaded, which the render forgets once it settles if they use `cache: "none"`. */
  loadedFonts: FontLoader[];
  /** Forgets `loadedFonts` in the renderer that prepared the source, which another one may render. */
  dropUnkept: () => void;
  fontFamilies: string[] | undefined;
  images: ImageSource[];
  graphemeImages: Record<string, string> | undefined;
  /** The `@font-face` files the source draws with, which a render loads again once the renderer evicted them. */
  fontFiles: string[];
  /** The `@font-face` files and the optional fonts that failed to load, which `fonts` leaves out. */
  failedFontFiles: string[];
  fontFetch: Omit<FontFetch, "signal">;
  /** Reads the source with the listed fonts as loading. The rules and fonts of `failed` move on to what follows them. */
  read: (
    failed: string[],
    signal: AbortSignal | undefined,
    onWarning: WarningOptions["onWarning"],
    loading?: number,
  ) => Awaitable<SourceNeeds>;
};

let createPrepared: <TSource, TLayout>(
  state: PreparedState<TSource, TLayout>,
) => Prepared<TSource, TLayout>;
let stateOf: <TSource, TLayout>(
  prepared: Prepared<TSource, TLayout>,
) => PreparedState<TSource, TLayout>;

/** A source with its layout options, the font subsets its text uses, and the images it draws, fetched. */
export class Prepared<TSource = unknown, TLayout = unknown> {
  readonly #state: PreparedState<TSource, TLayout>;

  private constructor(state: PreparedState<TSource, TLayout>) {
    this.#state = state;
  }

  // Lets this module read and create a `Prepared` while callers see no state or constructor.
  static {
    createPrepared = (state) => new Prepared(state);
    stateOf = (prepared) => prepared.#state;
  }
}

/** Lets the fonts of a document go when it is collected, where the runtime can tell. Rendered or not, nothing else needs them then. */
const abandoned =
  typeof FinalizationRegistry === "undefined"
    ? undefined
    : new FinalizationRegistry<() => void>((drop) => drop());

/** Registers the fonts of `state` for one call, with `use` taking the families it falls back through. */
function withFonts<TFamily extends RegisteredFamilyLike, T>(
  registry: FontRegistry<TFamily>,
  { fonts, fontFamilies, implicitFamilies, fontFetch }: PreparedState<unknown, unknown>,
  { signal, onWarning }: Pick<SourceExtras, "signal" | "onWarning">,
  use: (resources: ResolvedResources) => Awaitable<T>,
  holdFiles?: (lease: number) => Promise<string[]>,
): Promise<T> {
  return registry.resolveResources(
    {
      fonts: fonts && registry.loaders(fonts, { ...fontFetch, signal }),
      fontFamilies,
      implicitFamilies,
      holdFiles,
      onWarning,
      allowUrl: fontFetch.allowUrl,
    },
    use,
  );
}

/**
 * Reads what `source` needs under `layout`, then loads its font subsets and fetches the images `extras.images` lacks.
 *
 * @internal
 */
export async function prepareSource<TFamily extends RegisteredFamilyLike, TSource, TLayout>(
  registry: FontRegistry<TFamily>,
  source: TSource,
  layout: TLayout,
  extras: SourceExtras,
  needs: SourceReader,
): Promise<Prepared<TSource, TLayout>> {
  const state = await collect(registry, source, layout, extras, needs, true);

  await registry.dropOnFailure(state.fonts, async () => {
    const failed = await withFonts(registry, state, extras, (resolved) => resolved.failed);

    extras.signal?.throwIfAborted();
    state.fonts = state.fonts && registry.without(state.fonts, failed);
    state.failedFontFiles.push(...failed);
  });

  const prepared = createPrepared(state);
  const { loadedFonts } = state;

  if (loadedFonts.length > 0) {
    abandoned?.register(prepared, () => registry.dropUnkept(loadedFonts));
  }

  return prepared;
}

/**
 * {@link prepareSource} without fetching, running `needs` only when `fonts` holds `unicodeRange` subsets.
 *
 * @internal
 */
export async function readSource<TFamily extends RegisteredFamilyLike, TSource, TLayout>(
  registry: FontRegistry<TFamily>,
  source: TSource,
  layout: TLayout,
  extras: SourceExtras,
  needs: SourceReader,
): Promise<Prepared<TSource, TLayout>> {
  return createPrepared(await collect(registry, source, layout, extras, needs, false));
}

/** Whether `data` is an SVG that may hold text elements or XML entities. */
function mayBeSvg({ data }: ImageSource): boolean {
  const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
  const start = bytes[0] === 0xef ? 3 : 0;

  if (bytes.subarray(start).find((byte) => byte > 0x20) !== 0x3c) {
    return false;
  }

  return /<[^<>\s]*text|<!ENTITY/i.test(new TextDecoder().decode(bytes.subarray(start)));
}

/** The `items` not `seen` yet, which join them. */
function unseen<T>(items: T[] = [], seen: Set<T>): T[] {
  return items.filter((item) => !seen.has(item) && seen.add(item));
}

/** How {@link loadReached} loads what each read reaches. */
type Reach = FontLoad & {
  /** The `@font-face` files handled, each at most once. */
  tried: Set<string>;
  /** How to fetch `@font-face` files, which are left alone without it. */
  fetch?: FontFetch;
  /** The listed fonts a read reaches that are not cached yet. */
  uncachedOf?: (needs: SourceNeeds | undefined) => FontLoader[];
  signal?: AbortSignal;
};

/**
 * Leases or loads the fonts `latest` reaches, then reads again with `read` and loads what that
 * reaches, until a read reaches nothing new. Returns the last read. The `@font-face` files and
 * optional fonts that fail join `reach.failed`, which each read moves on from.
 *
 * A file that fails moves its rule on to its next `src`, which loads at once, and a rule out of URLs
 * or a listed subset without a glyph its `unicodeRange` claims moves the character on to the next
 * family, as a browser does. The next read reports that one. Each URL and listed font loads at most once, so a font the renderer evicts to fit
 * another cannot loop the reads.
 */
async function loadReached<TFamily extends RegisteredFamilyLike>(
  registry: FontRegistry<TFamily>,
  latest: SourceNeeds | undefined,
  read: () => Awaitable<SourceNeeds>,
  reach: Reach,
): Promise<SourceNeeds | undefined> {
  const { tried, fetch, uncachedOf, signal, lease } = reach;

  for (;;) {
    const pending = fetch ? unseen(latest?.fontFiles, tried) : [];
    const loaded = fetch ? unseen(latest?.loadedFontFiles, tried) : [];
    const evicted = registry.leaseFontFiles([...pending, ...loaded], reach);
    for (let missing = evicted; fetch && missing.length > 0;) {
      const failed = await registry.loadFontFiles(missing, fetch, reach);
      signal?.throwIfAborted();
      if (!latest?.moreFontFiles) {
        break;
      }
      const next = registry.nextFontFiles(lease, failed);
      missing = registry.leaseFontFiles(unseen(next, tried), reach);
    }

    signal?.throwIfAborted();

    const loaders = uncachedOf?.(latest);
    const loadedListed = loaders?.length && (await registry.cache(loaders, reach));

    signal?.throwIfAborted();

    if (pending.length === 0 && evicted.length === 0 && !loadedListed) {
      return latest;
    }

    latest = await read();
  }
}

/**
 * The state of a source nothing has read yet. The prepared source outlives the call that supplies
 * its first warning receiver and signal, so `read` is made here, out of their reach.
 */
function openState<TSource, TLayout>(
  source: TSource,
  layout: TLayout,
  { fonts, listed, keys }: { fonts?: FontLoader[]; listed?: ListedFont[]; keys?: string[] },
  { fontFamilies, graphemeImages }: SourceExtras,
  fontFetch: Omit<FontFetch, "signal">,
  needs: SourceReader,
  dropUnkept: () => void,
): PreparedState<TSource, TLayout> {
  const state: PreparedState<TSource, TLayout> = {
    source,
    layout,
    fonts,
    implicitFamilies: false,
    loadedFonts: [],
    dropUnkept,
    fontFamilies,
    images: [],
    graphemeImages,
    fontFiles: [],
    failedFontFiles: [],
    fontFetch,
    read: (failed, signal, onWarning, loading) =>
      needs(
        {
          ...bindingWarnings(onWarning, "needs"),
          // A bare key makes the read reach the family after the font that failed.
          fonts: listed?.map((font) => (failed.includes(font.key) ? { key: font.key } : font)),
          fontFamilies,
          fontScope: fontScope(keys, failed, loading),
          // An SVG's text and `@font-face` files count. A bitmap changes no read.
          images: state.images.filter(mayBeSvg),
          graphemeImages: state.graphemeImages,
        },
        signal,
      ),
  };

  return state;
}

/** Reads `source` and loads what it reaches, fetching its images and `@font-face` files under `fetchMissing`. */
async function collect<TFamily extends RegisteredFamilyLike, TSource, TLayout>(
  registry: FontRegistry<TFamily>,
  source: TSource,
  layout: TLayout,
  extras: SourceExtras,
  needs: SourceReader,
  fetchMissing: boolean,
): Promise<PreparedState<TSource, TLayout>> {
  const { fontFamilies, images = [], signal, onWarning, loadFallbacks, loadFallbackFonts } = extras;

  signal?.throwIfAborted();

  const fonts = await extras.fonts;

  signal?.throwIfAborted();

  const listed = fonts && registry.listed(fonts);
  const {
    sources = [],
    cache,
    throwOnError = true,
    fetchCache,
    fetch,
    timeout,
    maxBytes,
    allowUrl,
  }: Exclude<PrepareImagesInput, ImageLoader[]> = Array.isArray(images)
    ? { sources: images }
    : images;
  const fetchOptions = { fetch, timeout, maxBytes, allowUrl };
  const provided = sources.length > 0 ? await resolveImageLoaders({ sources, cache }) : [];

  if (!fetchMissing && !listed && !loadFallbacks && !loadFallbackFonts) {
    signal?.throwIfAborted();

    const state: PreparedState<TSource, TLayout> = openState(
      source,
      layout,
      { fonts },
      extras,
      { ...fetchOptions, fetchCache },
      needs,
      () => registry.dropUnkept(state.loadedFonts),
    );

    state.images = provided;
    state.failedFontFiles.push(...registry.refusedFiles(allowUrl));
    state.loadedFonts = fonts ? [...fonts] : [];

    return state;
  }

  const total = new DownloadTotal(maxBytes);
  const state: PreparedState<TSource, TLayout> = openState(
    source,
    layout,
    { fonts, listed, keys: fonts?.map((font) => registry.keyOf(font)) },
    extras,
    { ...fetchOptions, fetchCache },
    needs,
    () => registry.dropUnkept(state.loadedFonts),
  );
  const failed = state.failedFontFiles;

  if (!fetchMissing) {
    failed.push(...registry.refusedFiles(allowUrl));
  }

  // Each read parses the whole source. Report the last pass, including one that fails.
  let pending: TakumiWarning[] = [];
  const receiver = onWarning && ((warning: TakumiWarning) => pending.push(warning));
  let loading: number | undefined;
  const read = () => {
    pending = [];
    return state.read(failed, signal, receiver, loading);
  };
  /** Reads with every font of `state.fonts` loaded, falling back through the families the render does. */
  const readLoaded = (lease?: number) =>
    withFonts(registry, state, extras, (resolved) => {
      failed.push(...resolved.failed);
      pending = [];

      return needs(
        {
          ...bindingWarnings(receiver, "needs"),
          fontFamilies: resolved.fontFamilies,
          fontScope: fontScope(resolved.listed, failed, lease),
          images: state.images.filter(mayBeSvg),
          graphemeImages: state.graphemeImages,
        },
        signal,
      );
    });
  const readAgain = () => (fonts ? readLoaded() : read());

  const failedImages: FailedImage[] = [];
  const loadImages = async (urls: string[]): Promise<ImageSource[]> => {
    const options = {
      ...fetchOptions,
      urls,
      sources: provided,
      store: downloadStore(fetchOptions.fetch),
      fetchCache,
      graphemeImages: new Set(Object.values(state.graphemeImages ?? {})),
      signal,
      total,
    };
    const { images, failed } = throwOnError
      ? { images: await fetchImages(options), failed: [] }
      : await fetchImagesSettled(options);

    failedImages.push(...failed);

    return images.map((image) => ({ cache, ...image }));
  };

  /** Draws the graphemes of `assets` as their images, and returns what a read finds after that. */
  const drawGraphemes = async (assets: FallbackAsset[], coverage: SourceNeeds) => {
    const drawn = Object.fromEntries(
      assets.flatMap((asset) => (asset.type === "image" ? [[asset.grapheme, asset.src]] : [])),
    );
    const wanted = new Set(Object.values(drawn));

    if (wanted.size === 0) {
      return coverage;
    }

    state.graphemeImages = { ...state.graphemeImages, ...drawn };

    const mapped = await readAgain();
    const known = new Set(state.images.map(({ src }) => src));
    const unloaded = new Set(mapped.images.filter((src) => wanted.has(src) && !known.has(src)));

    if (!fetchMissing || unloaded.size === 0) {
      return mapped;
    }

    for (const image of await loadImages([...unloaded])) {
      if (unloaded.delete(image.src)) {
        state.images.push(image);
      }
    }

    // A cluster whose image did not load falls back to the fonts.
    state.graphemeImages = Object.fromEntries(
      Object.entries(state.graphemeImages).filter(([, src]) => !unloaded.has(src)),
    );

    return readAgain();
  };

  const tried = new Set<string>();
  const cached = new Set<number>();
  const added: FontLoader[] = [];
  /** Loads the fonts the source reaches and what the hooks add, and returns what no font provides when something asks. */
  const loadFonts = async (
    first: SourceNeeds | undefined,
    lease: number,
  ): Promise<SourceNeeds | undefined> => {
    const fetch = { ...state.fontFetch, signal, total };
    const reach = {
      lease,
      allowUrl,
      failed,
      onWarning,
      tried,
      fetch: fetchMissing ? fetch : undefined,
      signal,
    };
    const reached = await loadReached(registry, first, read, {
      ...reach,
      uncachedOf: (needs) =>
        listed
          ? registry.loaders(
              unseen(needs?.fonts, cached).flatMap((id) => fonts[id] ?? []),
              fetch,
            )
          : [],
    });
    const loads = listed && reached?.fonts;
    const subset = loads ? fonts.filter((_, id) => loads.includes(id)) : fonts;

    state.fonts = subset && registry.without(subset, failed);

    // Without a fetch, a read checks what no font draws only for the hooks.
    if (!fetchMissing && !loadFallbacks && !loadFallbackFonts) {
      return undefined;
    }

    // A read saw each listed font as loading, which a listed font that failed makes wrong, and
    // saw none of the fonts when none is listed.
    const complete = !fonts || (listed && state.fonts?.length === subset?.length);
    const seen = (complete && reached) || (await readAgain());
    const { fallbacks = [] } = seen;
    const assets = (fallbacks.length > 0 && (await loadFallbacks?.(fallbacks))) || [];

    signal?.throwIfAborted();

    const coverage = await drawGraphemes(assets, seen);
    const { missingCharacters: missing = [] } = coverage;

    added.push(
      ...assets.flatMap((asset) => (asset.type === "font" ? [asset.font] : [])),
      ...((missing.length > 0 && (await loadFallbackFonts?.([...missing]))) || []),
    );
    signal?.throwIfAborted();

    if (added.length === 0) {
      return coverage;
    }

    // The fonts that failed stay out, though the hook's fonts may reuse their keys, and an earlier
    // failure under a key the hook returns again does not keep the hook's font out.
    const loadable = state.fonts ? registry.without(state.fonts, failed) : [];

    registry.clearFailures(added, failed);

    return registry.dropOnFailure(added, async () => {
      if (fontFamilies) {
        await withFonts(
          registry,
          { ...state, fonts: added, fontFamilies: undefined },
          extras,
          (resolved) => {
            failed.push(...resolved.failed);
            state.fontFamilies = [...new Set([...fontFamilies, ...(resolved.fontFamilies ?? [])])];
          },
        );
      }

      state.fonts = [...loadable, ...added];
      // Without `fonts` or `fontFamilies`, the hook's fonts join the registered fallback chain.
      state.implicitFamilies = !fonts && !fontFamilies;

      // The added families can reach `@font-face` files the earlier reads did not.
      const readAdded = () => readLoaded(lease);
      return loadReached(registry, await readAdded(), readAdded, reach);
    });
  };

  try {
    const coverage = await registry.dropOnFailure(fonts, () =>
      registry.leased(async (lease) => {
        loading = lease;
        let first = fetchMissing ? await read() : undefined;

        state.images = first ? await loadImages(first.images) : provided;

        if (first ? state.images.some(mayBeSvg) : listed) {
          first = await read();
        }

        return loadFonts(first, lease);
      }),
    );

    warnUndrawn(
      coverage?.missingCharacters ?? [],
      fetchMissing || !onWarning ? (coverage?.unresolvedFamilies ?? []) : [],
      failedImages,
      fetchMissing ? receiver : onWarning,
    );

    if (!fetchMissing) {
      // A direct render will report the source diagnostics itself.
      pending = [];
    }
  } finally {
    for (const { code, message } of pending) {
      warn(onWarning, code, message);
    }
  }

  state.fonts = state.fonts && registry.without(state.fonts, failed);
  state.fontFiles = [...tried].filter((url) => !failed.includes(url));
  state.loadedFonts = [
    ...((listed ? fonts?.filter((_, id) => cached.has(id)) : fonts) ?? []),
    ...added,
  ];

  return state;
}

/**
 * Calls `call` with the binding options for rendering `prepared` with `output`. The layout `prepared` holds wins.
 *
 * @internal
 */
export async function renderPrepared<
  TFamily extends RegisteredFamilyLike,
  TSource,
  TLayout,
  TOutput extends WarningOptions & { signal?: AbortSignal },
  TResult,
>(
  registry: FontRegistry<TFamily>,
  prepared: Prepared<TSource, TLayout>,
  output: TOutput,
  call: (
    source: TSource,
    options: TLayout & Omit<TOutput, "signal" | "onWarning"> & Omit<NeedsRequest, "fonts">,
    signal: AbortSignal | undefined,
  ) => Awaitable<TResult>,
  optionWarnings?: "render" | "animation",
): Promise<TResult> {
  const state = stateOf(prepared);
  const { signal, onWarning, ...encoding } = output;

  signal?.throwIfAborted();

  /** Leases the files the source draws with, loads the evicted ones again, and returns the ones that failed. */
  const holdFiles = async (lease: number) => {
    const failed = [...state.failedFontFiles];
    const fetch = {
      ...state.fontFetch,
      signal,
      total: new DownloadTotal(state.fontFetch.maxBytes),
    };
    const load = { lease, failed, onWarning, allowUrl: fetch.allowUrl };
    const evicted = registry.leaseFontFiles(state.fontFiles, load);

    if (evicted.length > 0) {
      await registry.loadFontFiles(evicted, fetch, load);
    }

    if (failed.length > state.failedFontFiles.length) {
      // Only another read reaches the next `src` of a rule whose file failed again.
      const tried = new Set([...state.fontFiles, ...failed]);
      const read = () => state.read(failed, signal, onWarning, lease);

      await loadReached(registry, await read(), read, { ...load, tried, fetch, signal });
    }

    return failed.slice(state.failedFontFiles.length);
  };

  try {
    return await withFonts(
      registry,
      state,
      { signal, onWarning },
      ({ fontFamilies, listed, failed }) => {
        signal?.throwIfAborted();

        // A source that was never read, as a direct render's, names no files to check. Another
        // render can add one until the call.
        const refused = registry
          .refusedFiles(state.fontFetch.allowUrl)
          .filter((url) => !state.fontFiles.includes(url));

        const effective = { ...encoding, ...state.layout };
        if (optionWarnings) {
          warnOptionValues(optionWarnings, effective, onWarning);
        }

        return call(
          state.source,
          {
            ...effective,
            ...bindingWarnings(onWarning, "render"),
            images: state.images,
            fontFamilies,
            fontScope: fontScope(listed, [
              ...new Set([...state.failedFontFiles, ...failed, ...refused]),
            ]),
            graphemeImages: state.graphemeImages,
          },
          signal,
        );
      },
      state.fontFiles.length > 0 ? holdFiles : undefined,
    );
  } finally {
    registry.dropUnkept(state.loadedFonts);
    state.dropUnkept();
  }
}

function warnOptionValues(
  kind: "render" | "animation",
  options: { format?: unknown; quality?: unknown; lossless?: unknown; dithering?: unknown },
  onWarning: WarningOptions["onWarning"],
): void {
  const format = options.format ?? (kind === "animation" ? "webp" : "png");
  const isLossy = format === "jpeg" || (format === "webp" && options.lossless !== true);
  if (
    isLossy &&
    typeof options.quality === "number" &&
    Number.isFinite(options.quality) &&
    options.quality > 100
  ) {
    warnOption(
      onWarning,
      "quality",
      "unknown-option",
      `clamped \`quality\` from ${options.quality} to 100, since \`quality\` must be a number from 0 to 100.`,
    );
  }
  if (kind === "render" && options.dithering === "floyd-steinberg") {
    warnOption(
      onWarning,
      "dithering",
      "deprecated-option",
      '`dithering: "floyd-steinberg"` is treated as `"ordered-bayer"`. Use `"ordered-bayer"` or `"none"`.',
    );
  }
}
