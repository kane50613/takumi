/**
 * The outputs whose code ships as a WebAssembly chunk apart from the core binary, so a render that
 * never writes one never loads it. `raster` draws and encodes images.
 */
export type Chunk = "raster" | "svg" | "pdf" | "paint";

/** A chunk's compiled module or bytes, or a promise of either. */
type ChunkBinary =
  | WebAssembly.Module
  | BufferSource
  | PromiseLike<WebAssembly.Module | BufferSource>;

/**
 * A chunk's binary, or a promise of it or of a module namespace holding it, as a
 * `@takumi-rs/wasm/chunks/*` entry exports one.
 */
export type ChunkSource = ChunkBinary | PromiseLike<ChunkBinary | { default: ChunkBinary }>;

/** The core instance's exports, which every chunk imports as `primary`. */
let core: WebAssembly.Exports | undefined;
/** How the core binary was split: its chunks, and the table their placeholders sit in. */
let split: { chunks: readonly string[]; table: string } | undefined;
const loaded = new Set<string>();
const loading = new Map<string, Promise<void>>();
let readSync: ((chunk: Chunk) => WebAssembly.Module | BufferSource) | undefined;

/**
 * The imports that stand in for each chunk's functions until it loads, which the glue adds to the
 * core binary's imports. A placeholder loads its chunk synchronously, then calls what replaced it.
 *
 * @internal
 */
export function chunkImports(chunks: readonly string[], table: string): Record<string, object> {
  split = { chunks, table };

  return Object.fromEntries(
    chunks.map((chunk) => [
      `placeholder.${chunk}`,
      new Proxy(
        {},
        {
          get: (_, index) =>
            typeof index === "string"
              ? (...args: unknown[]) => {
                  instantiate(chunk, compileSync(chunk));

                  return placeholderTable().get(Number(index))(...args);
                }
              : undefined,
        },
      ),
    ]),
  );
}

/**
 * Takes the exports of the core instance the glue made, which chunks link against.
 *
 * @internal
 */
export function bindChunks(exports: WebAssembly.Exports): void {
  core = exports;
  loaded.clear();
  loading.clear();
}

/**
 * Lets a placeholder load a chunk without waiting, on runtimes that can read and compile a binary
 * synchronously, such as Node.js and Bun.
 *
 * @internal
 */
export function readChunksWith(read: (chunk: Chunk) => WebAssembly.Module | BufferSource): void {
  readSync = read;
}

/**
 * Loads `chunk` into the core instance from `source`, unless the binary was built without it or it
 * has loaded. A render that writes the chunk's output waits for this first.
 */
export function loadChunk(chunk: Chunk, source: () => ChunkSource): Promise<void> {
  if (!split?.chunks.includes(chunk) || loaded.has(chunk)) {
    return Promise.resolve();
  }

  let pending = loading.get(chunk);

  if (!pending) {
    pending = (async () => {
      const resolved = await source();
      const binary = await (isModuleNamespace(resolved) ? resolved.default : resolved);
      const module =
        binary instanceof WebAssembly.Module ? binary : await WebAssembly.compile(binary);

      if (!loaded.has(chunk)) {
        await WebAssembly.instantiate(module, { primary: linkedCore() });
        loaded.add(chunk);
      }
    })();
    pending.catch(() => loading.delete(chunk));
    loading.set(chunk, pending);
  }

  return pending;
}

function isModuleNamespace(
  value: ChunkBinary | { default: ChunkBinary },
): value is { default: ChunkBinary } {
  return typeof value === "object" && value !== null && "default" in value;
}

/** The chunk's module, read and compiled on the spot, for a placeholder called before it loaded. */
function compileSync(chunk: string): WebAssembly.Module | undefined {
  if (loaded.has(chunk)) {
    return undefined;
  }

  if (!readSync) {
    throw new Error(
      `takumi's ${chunk} code has not loaded. Render through takumi-js or @takumi-rs/wasm, which load it first, or call loadChunk("${chunk}", source) before this render`,
    );
  }

  const binary = readSync(chunk as Chunk);

  return binary instanceof WebAssembly.Module ? binary : new WebAssembly.Module(binary);
}

/** Links `module` into the core instance, which fills the chunk's slots of the placeholder table. */
function instantiate(chunk: string, module: WebAssembly.Module | undefined): void {
  if (!module || loaded.has(chunk)) {
    return;
  }

  new WebAssembly.Instance(module, { primary: linkedCore() });
  loaded.add(chunk);
}

function linkedCore(): WebAssembly.Exports {
  if (!core) {
    throw new Error("takumi's WebAssembly binary has not loaded");
  }

  return core;
}

function placeholderTable(): WebAssembly.Table {
  const table = split && core?.[split.table];

  if (!(table instanceof WebAssembly.Table)) {
    throw new Error("takumi's WebAssembly binary exports no placeholder table");
  }

  return table;
}

let defaultFont: Promise<Uint8Array<ArrayBuffer>> | undefined;

/**
 * The bytes of the font a render falls back to, which the core binary leaves out. `source` gives
 * the `@takumi-rs/wasm/chunks/font` entry, a module holding the font in its memory. It loads once.
 *
 * @internal
 */
export function loadDefaultFont(source: () => ChunkSource): Promise<Uint8Array<ArrayBuffer>> {
  if (!defaultFont) {
    const loading = (async () => {
      const resolved = await source();
      const binary = await (isModuleNamespace(resolved) ? resolved.default : resolved);
      const module =
        binary instanceof WebAssembly.Module ? binary : await WebAssembly.compile(binary);
      const { memory, length } = new WebAssembly.Instance(module).exports;

      if (!(memory instanceof WebAssembly.Memory) || !(length instanceof WebAssembly.Global)) {
        throw new Error("takumi's default font chunk exports no memory and length");
      }

      return new Uint8Array(memory.buffer, 0, Number(length.value)).slice();
    })();

    loading.catch(() => {
      defaultFont = undefined;
    });
    defaultFont = loading;
  }

  return defaultFont;
}
