// Checks which names editors strike through in the declarations the packages publish in `dist`, so
// it needs them built first. `@takumi-rs/helpers/renderer` leaves in v3, while the packages that
// share its types export the same names to stay.
import { join } from "node:path";
import { API, ModuleKind, ModuleResolutionKind } from "typescript/async";
import { createFileSystemLayer } from "typescript/fs";

const REPORTS_DEPRECATED = 6385;

const image = [
  "AnimationOutputFormatOptions",
  "ByteBuf",
  "Font",
  "FontDetails",
  "FontLoader",
  "ImageLoader",
  "ImageSource",
  "ImagesInput",
  "OutputFormatOptions",
];
const document = ["FontLoader", "ImagesInput"];
const entry = [
  ...image,
  "BackendAnimationOptions",
  "BackendRenderOptions",
  "BackendSvgOptions",
  "FontBackend",
  "FontRegistry",
  "ImageCacheMode",
  "JsonSource",
  "RegisteredFamilyLike",
  "RenderExtras",
  "ResolvedRenderOptions",
  "resolveImageLoaders",
  "toNativeSource",
  "withRenderInput",
];

const modules = [
  { path: "takumi-helpers/dist/renderer", names: entry, deprecated: true },
  { path: "takumi-napi/dist/export", names: image, deprecated: false },
  { path: "takumi-wasm/dist/export", names: image, deprecated: false },
  { path: "takumi-pdf-js/dist/export", names: document, deprecated: false },
  { path: "takumi-paint/dist/export", names: document, deprecated: false },
].flatMap((module) => [
  { ...module, path: `${module.path}.mjs` },
  { ...module, path: `${module.path}.cjs` },
]);

const root = join(import.meta.dir, "../../..");
const files = modules.map(({ path, names }, index): [string, string] => [
  join(import.meta.dir, `deprecations-${index}.ts`),
  `import type { ${names.join(", ")} } from ${JSON.stringify(join(root, path))};`,
]);

const api = new API({ cwd: root });
const snapshot = await api.createSnapshot({
  fileSystem: createFileSystemLayer(files),
  createPrograms: [
    {
      rootFiles: files.map(([file]) => file),
      compilerOptions: {
        module: ModuleKind.Preserve,
        moduleResolution: ModuleResolutionKind.Bundler,
        noEmit: true,
        skipLibCheck: true,
      },
    },
  ],
});
const faults: string[] = [];

for (const { program } of snapshot.getProjects()) {
  for (const [index, { path, names, deprecated }] of modules.entries()) {
    const [file, source] = files[index]!;
    const unresolved = await program.getSemanticDiagnostics(file);
    // The message names the type an alias leads to, so the import is read from its position.
    const struck = (await program.getSuggestionDiagnostics(file))
      .filter(({ code }) => code === REPORTS_DEPRECATED)
      .map(({ pos, end }) => source.slice(pos, end).trim());

    faults.push(
      ...unresolved.map(({ text }) => `${path}: ${text}`),
      ...names
        .filter((name) => struck.includes(name) !== deprecated)
        .map((name) => `${path}: ${name} ${deprecated ? "lost its" : "has a"} @deprecated mark`),
    );
  }
}

await snapshot.dispose();
await api.close();

if (faults.length > 0) {
  console.error(faults.join("\n"));
  process.exit(1);
}
