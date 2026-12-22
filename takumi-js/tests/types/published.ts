// Checks the declarations the packages publish in `dist`, so it needs them built first. A
// declaration build that cannot resolve a type writes `any`, which plain assignability accepts.
import type * as core from "@takumi-rs/core";
import type * as coreRequire from "@takumi-rs/core" with { "resolution-mode": "require" };
import type * as wasm from "@takumi-rs/wasm";
import type * as wasmRequire from "@takumi-rs/wasm" with { "resolution-mode": "require" };
import type * as js from "takumi-js";
import type * as jsRequire from "takumi-js" with { "resolution-mode": "require" };
import type * as response from "takumi-js/response";
import type * as responseRequire from "takumi-js/response" with { "resolution-mode": "require" };

type Expect<T extends true> = T;

type IsAny<T> = 0 extends 1 & T ? true : false;

/** Whether `T` is a type of its own, neither `any` nor the `never` a missing member gives. */
type Known<T> = [T] extends [never] ? false : IsAny<T> extends true ? false : true;

/** The type of `T[K]`, or `never` when `T` has no such member. */
type MemberOf<T, K extends PropertyKey> = K extends keyof T ? T[K] : never;

/** The return type of method `K` of `T`, or `never` when `T` has no such method. */
type ReturnOf<T, K extends PropertyKey> =
  IsAny<MemberOf<T, K>> extends true
    ? any
    : MemberOf<T, K> extends (...args: never[]) => infer Result
      ? Result
      : never;

/** The instance type of class `K` of `M`, or `never` when `M` has no such class. */
type InstanceOf<M, K extends PropertyKey> =
  IsAny<MemberOf<M, K>> extends true
    ? any
    : MemberOf<M, K> extends abstract new (...args: never[]) => infer Instance
      ? Instance
      : never;

/** Whether `Actual` is a promise of `Expected`, rather than `any` or a promise of `any`. */
type ResolvesTo<Actual, Expected> =
  Known<Actual> extends false
    ? false
    : [Actual] extends [Promise<infer Value>]
      ? Known<Value> extends false
        ? false
        : [Value] extends [Expected]
          ? true
          : false
      : false;

/** The members of `T` typed `any`, and the methods that return `any` or a promise of `any`. */
type AnyMethods<T> = {
  [K in keyof T]: IsAny<T[K]> extends true
    ? K
    : T[K] extends (...args: never[]) => infer Result
      ? IsAny<Result> extends true
        ? K
        : IsAny<Awaited<Result>> extends true
          ? K
          : never
      : never;
}[keyof T];

/** `true` when every check in `Checks` holds, else the names of the ones that fail. */
type Passes<Checks> = {
  [K in keyof Checks]: Checks[K] extends true ? never : K;
}[keyof Checks] extends infer Failing
  ? [Failing] extends [never]
    ? true
    : Failing
  : never;

type Measured = { width: number; height: number };

/**
 * What `render` of `M` returns for image options without `report`, its fourth overload, since
 * inferring from an overloaded function sees only its last signature.
 */
type ImageRender<M> =
  MemberOf<M, "render"> extends {
    (...args: infer _A1): infer _R1;
    (...args: infer _A2): infer _R2;
    (...args: infer _A3): infer _R3;
    (...args: infer _A4): infer ImageResult;
    (...args: infer _A5): infer _R5;
    (...args: infer _A6): infer _R6;
  }
    ? ImageResult
    : never;

/** What a renderer class and an entry both have. */
type SharedFunctions<M> = {
  measure: ResolvesTo<ReturnOf<M, "measure">, Measured>;
  renderAnimation: ResolvesTo<ReturnOf<M, "renderAnimation">, Uint8Array>;
};

type RenderFunctions<M> = SharedFunctions<M> & {
  render: ResolvesTo<ReturnOf<M, "render">, Uint8Array>;
};

/** The PDF and paint functions, which a renderer of your own has too. */
type DocumentFunctions<M> = {
  renderPdf: ResolvesTo<ReturnOf<M, "renderPdf">, Uint8Array>;
  measurePdf: ResolvesTo<ReturnOf<M, "measurePdf">, Measured>;
  paint: ResolvesTo<ReturnOf<M, "paint">, js.PaintTree>;
};

/** An entry's functions: the render functions, and a renderer of your own that has them too. */
type EntryFunctions<M> = SharedFunctions<M> &
  DocumentFunctions<M> & {
    render: ResolvesTo<ImageRender<M>, Uint8Array>;
    /** SVG output is a `format` of `render`, not a function of its own. */
    noRenderSvg: "renderSvg" extends keyof M ? false : true;
    /** A renderer of your own comes from `new Renderer()`. */
    noCreateRenderer: "createRenderer" extends keyof M ? false : true;
    renderer: Passes<OwnRenderer<InstanceOf<M, "Renderer">>>;
    fromHtml: ResolvesTo<ReturnOf<M, "fromHtml">, js.ElementTree>;
  };

/** A renderer from `new Renderer()`: every output, its cache, and disposal. */
type OwnRenderer<R> = SharedFunctions<R> &
  DocumentFunctions<R> & {
    known: Known<R>;
    render: ResolvesTo<ImageRender<R>, Uint8Array>;
    cache: Known<MemberOf<R, "cache">>;
    dispose: [MemberOf<R, typeof Symbol.dispose>] extends [() => void] ? true : false;
  };

type ImageResponseClass<R> = {
  known: Known<R>;
  response: [R] extends [Response] ? true : false;
  ready: ResolvesTo<MemberOf<R, "ready">, void>;
  warnings: Known<MemberOf<R, "warnings">> extends true
    ? MemberOf<R, "warnings"> extends readonly js.TakumiWarning[]
      ? true
      : false
    : false;
};

type RendererClass<R> = RenderFunctions<R> & {
  known: Known<R>;
  noMethodReturnsAny: [AnyMethods<R>] extends [never] ? true : false;
};

type WasmRendererClass<R> = RendererClass<R> & {
  renderAsDataUrl: ResolvesTo<ReturnOf<R, "renderAsDataUrl">, string>;
};

/** Whether `T` is known and leaves out the font scope the wrapper sets for each render. */
type HidesFontScope<T> =
  Known<T> extends false
    ? false
    : [Extract<keyof T, "fontScope" | "fontKeys" | "failedFontFiles">] extends [never]
      ? true
      : false;

type PublicOptions<Render, Svg, Animation> = {
  render: HidesFontScope<Render>;
  renderSvg: HidesFontScope<Svg>;
  renderAnimation: HidesFontScope<Animation>;
};

/** Whether render options leave the renderer and the WebAssembly binary to the export conditions. */
type NoRendererChoice<Options> = {
  known: Known<Options>;
  noRenderer: "renderer" extends keyof Options ? false : true;
  noModule: "module" extends keyof Options ? false : true;
};

export type Checks = [
  Expect<Known<js.ElementTree>>,
  Expect<Passes<NoRendererChoice<js.ImageRenderOptions>>>,
  Expect<Passes<NoRendererChoice<js.RenderPdfOptions>>>,
  Expect<Passes<EntryFunctions<typeof js>>>,
  Expect<Passes<EntryFunctions<typeof jsRequire>>>,
  Expect<Passes<ImageResponseClass<InstanceOf<typeof response, "ImageResponse">>>>,
  Expect<Passes<ImageResponseClass<InstanceOf<typeof responseRequire, "ImageResponse">>>>,
  Expect<Passes<RendererClass<InstanceOf<typeof core, "Renderer">>>>,
  Expect<Passes<RendererClass<InstanceOf<typeof coreRequire, "Renderer">>>>,
  Expect<Passes<WasmRendererClass<InstanceOf<typeof wasm, "Renderer">>>>,
  Expect<Passes<WasmRendererClass<InstanceOf<typeof wasmRequire, "Renderer">>>>,
  Expect<
    Passes<PublicOptions<core.RenderOptions, core.SvgRenderOptions, core.RenderAnimationOptions>>
  >,
  Expect<
    Passes<
      PublicOptions<
        coreRequire.RenderOptions,
        coreRequire.SvgRenderOptions,
        coreRequire.RenderAnimationOptions
      >
    >
  >,
  Expect<
    Passes<PublicOptions<wasm.RenderOptions, wasm.SvgRenderOptions, wasm.RenderAnimationOptions>>
  >,
  Expect<
    Passes<
      PublicOptions<
        wasmRequire.RenderOptions,
        wasmRequire.SvgRenderOptions,
        wasmRequire.RenderAnimationOptions
      >
    >
  >,
];
