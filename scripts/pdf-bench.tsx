/**
 * Compares takumi-pdf (native and WebAssembly, JSX and HTML string), @react-pdf/renderer, and
 * Puppeteer + Chrome on the same 80-line invoice with Inter and 48 px (36 pt) margins on all sides.
 *
 * Requires Google Chrome installed locally for the Puppeteer run.
 *
 * Run in an empty folder:
 *   bun add takumi-pdf react @react-pdf/renderer puppeteer-core
 *   bun pdf-bench.tsx
 */
import { mkdir, readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { join } from "node:path";
import type { RenderOptions } from "takumi-pdf";

const WARM_RUNS = 20;
const TRIALS = 5;
const CSS_URL = "https://fonts.googleapis.com/css2?family=Inter:wght@400;700&display=swap";
const FONT_DIR = join(import.meta.dir, "fonts");

const items = Array.from({ length: 80 }, (_, i) => ({
  description: `Line item ${i + 1}: professional services rendered during the billing period`,
  qty: (i % 4) + 1,
  unit: 120 + i * 7,
}));

const total = items.reduce((sum, item) => sum + item.qty * item.unit, 0);

const invoiceCss = `
  main { display: flex; flex-direction: column; font-size: 13px; color: #111827; font-family: Inter, sans-serif; }
  .header { display: flex; justify-content: space-between; border-bottom: 1px solid #d1d5db; padding-bottom: 16px; margin-bottom: 16px; }
  h1 { font-size: 24px; font-weight: 700; margin: 0; }
  p { margin: 0; }
  .rows { display: flex; flex-direction: column; }
  .row { display: flex; padding: 4px 0; break-inside: avoid; }
  .description { flex: 1; padding-right: 16px; }
  .qty { width: 32px; text-align: right; }
  .price { width: 90px; text-align: right; }
  .total { display: flex; justify-content: space-between; border-top: 1px solid #d1d5db; margin-top: 16px; padding-top: 8px; font-weight: 700; }
`;

const invoiceRowsHtml = items
  .map(
    (item) =>
      `<div class="row"><span class="description">${item.description}</span><span class="qty">${item.qty}</span><span class="price">$${(item.qty * item.unit).toFixed(2)}</span></div>`,
  )
  .join("");

const takumiInvoiceHtml = `<style>${invoiceCss}</style><main><div class="header"><h1>Invoice INV-2026-001</h1><p>Due August 31, 2026</p></div><div class="rows">${invoiceRowsHtml}</div><div class="total"><span>Total</span><span>$${total.toFixed(2)}</span></div></main>`;

const takumiFooterHtml =
  '<div style="width:100%;text-align:center;font-size:10px;color:#6b7280">Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>';

async function interFonts(): Promise<{ regular: string; bold: string }> {
  const regular = join(FONT_DIR, "inter-400.ttf");
  const bold = join(FONT_DIR, "inter-700.ttf");

  if ((await Bun.file(regular).exists()) && (await Bun.file(bold).exists())) {
    return { regular, bold };
  }
  const cssResponse = await fetch(CSS_URL, {
    headers: { "user-agent": "curl/8" },
  });
  if (!cssResponse.ok) {
    throw new Error(`font css request failed: ${cssResponse.status}`);
  }
  const css = await cssResponse.text();
  const urls = [...css.matchAll(/url\((https:[^)]+\.ttf)\)/g)].flatMap((m) => (m[1] ? [m[1]] : []));
  const [regularUrl, boldUrl] = urls;
  if (!regularUrl || !boldUrl) {
    throw new Error(`expected 2 ttf urls, got ${urls.length}`);
  }
  await mkdir(FONT_DIR, { recursive: true });
  const downloads: [string, string][] = [
    [regular, regularUrl],
    [bold, boldUrl],
  ];
  for (const [path, url] of downloads) {
    const fontResponse = await fetch(url);
    if (!fontResponse.ok) {
      throw new Error(`font download failed: ${fontResponse.status}`);
    }
    await Bun.write(path, await fontResponse.arrayBuffer());
  }
  return { regular, bold };
}

type RunResult = {
  engine: string;
  coldMs: number;
  warmMedianMs: number;
  warmMinMs: number;
  warmMaxMs: number;
  bytes: number;
  untaggedBytes?: number;
};

function isNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function parseRunResult(line: string): RunResult {
  const parsed: unknown = JSON.parse(line);
  if (typeof parsed !== "object" || parsed === null) {
    throw new Error(`expected JSON object, got: ${line}`);
  }
  const obj = Object.fromEntries(Object.entries(parsed));
  const { engine, coldMs, warmMedianMs, warmMinMs, warmMaxMs, bytes, untaggedBytes } = obj;
  if (
    typeof engine !== "string" ||
    !isNumber(coldMs) ||
    !isNumber(warmMedianMs) ||
    !isNumber(warmMinMs) ||
    !isNumber(warmMaxMs) ||
    !isNumber(bytes) ||
    (untaggedBytes !== undefined && !isNumber(untaggedBytes))
  ) {
    throw new Error(`unexpected benchmark payload: ${line}`);
  }
  return {
    engine,
    coldMs,
    warmMedianMs,
    warmMinMs,
    warmMaxMs,
    bytes,
    untaggedBytes,
  };
}

function median(values: number[]): number {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  const upper = sorted[mid];
  if (upper === undefined) {
    throw new Error("cannot compute median of empty array");
  }
  if (sorted.length % 2 === 1) {
    return upper;
  }
  const lower = sorted[mid - 1];
  if (lower === undefined) {
    return upper;
  }
  return (lower + upper) / 2;
}

async function readStream(stream: NodeJS.ReadableStream): Promise<Uint8Array> {
  const chunks: Buffer[] = [];
  for await (const chunk of stream) {
    chunks.push(typeof chunk === "string" ? Buffer.from(chunk) : chunk);
  }
  return new Uint8Array(Buffer.concat(chunks));
}

async function measureOne(
  engine: string,
  start: number,
  renderOnce: () => Promise<Uint8Array>,
  untaggedOnce?: () => Promise<Uint8Array>,
): Promise<RunResult> {
  const first = await renderOnce();
  const coldMs = performance.now() - start;
  const times: number[] = [];

  for (let i = 0; i < WARM_RUNS; i++) {
    const runStart = performance.now();
    await renderOnce();
    times.push(performance.now() - runStart);
  }

  const warmMedianMs = median(times);
  const untaggedBytes = untaggedOnce ? (await untaggedOnce()).byteLength : undefined;

  return {
    engine,
    coldMs,
    warmMedianMs,
    warmMinMs: Math.min(...times),
    warmMaxMs: Math.max(...times),
    bytes: first.byteLength,
    untaggedBytes,
  };
}

function TakumiInvoice() {
  return (
    <main tw="flex flex-col text-[13px] text-gray-900">
      <div tw="flex justify-between border-b border-gray-300 pb-4 mb-4">
        <h1 tw="m-0 text-2xl font-bold">Invoice INV-2026-001</h1>
        <p tw="m-0">Due August 31, 2026</p>
      </div>
      <div tw="flex flex-col">
        {items.map((item, i) => (
          <div key={i} tw="flex py-1" style={{ breakInside: "avoid" }}>
            <span tw="flex-1 pr-4">{item.description}</span>
            <span tw="w-8 text-right">{item.qty}</span>
            <span tw="w-[90px] text-right">${(item.qty * item.unit).toFixed(2)}</span>
          </div>
        ))}
      </div>
      <div tw="flex justify-between border-t border-gray-300 mt-4 pt-2 font-bold">
        <span>Total</span>
        <span>${total.toFixed(2)}</span>
      </div>
    </main>
  );
}

const takumiFooter = (
  <div tw="w-full text-center text-[10px] text-gray-500">
    Page <span className="pageNumber" /> of <span className="totalPages" />
  </div>
);

async function runSingle(engine: string): Promise<void> {
  const fonts = await interFonts();

  if (engine === "takumi-native" || engine === "takumi-native-html") {
    const fontData = [await Bun.file(fonts.regular).bytes(), await Bun.file(fonts.bold).bytes()];
    const t0 = performance.now();
    const { render } = await import("takumi-pdf");
    const warnings: string[] = [];
    const options: RenderOptions = {
      size: "a4",
      margin: 48,
      fonts: fontData,
      fontFamilies: ["Inter"],
      footer: engine === "takumi-native-html" ? takumiFooterHtml : takumiFooter,
      onWarning: (warning: { code: string; message: string }) =>
        warnings.push(`${warning.code}: ${warning.message}`),
    };
    const res = await measureOne(
      engine,
      t0,
      () =>
        engine === "takumi-native-html"
          ? render(takumiInvoiceHtml, options)
          : render(<TakumiInvoice />, options),
      () =>
        engine === "takumi-native-html"
          ? render(takumiInvoiceHtml, { ...options, tagged: false })
          : render(<TakumiInvoice />, { ...options, tagged: false }),
    );
    if (warnings.length > 0) {
      throw new Error(`unexpected warnings in ${engine} run: ${warnings.join("; ")}`);
    }
    console.log(JSON.stringify(res));
    return;
  }

  if (engine === "takumi-wasm" || engine === "takumi-wasm-html") {
    const fontData = [await Bun.file(fonts.regular).bytes(), await Bun.file(fonts.bold).bytes()];
    const require = createRequire(import.meta.url);
    const wasmPath = require.resolve("takumi-pdf/takumi_pdf_wasm_bg.wasm");
    const t0 = performance.now();
    const [{ default: init, render }, wasmBytes] = await Promise.all([
      import("takumi-pdf/no-init"),
      readFile(wasmPath),
    ]);
    await init({ module_or_path: wasmBytes });
    const options: RenderOptions = {
      size: "a4",
      margin: 48,
      fonts: fontData,
      fontFamilies: ["Inter"],
      footer: engine === "takumi-wasm-html" ? takumiFooterHtml : takumiFooter,
    };
    const res = await measureOne(
      engine,
      t0,
      () =>
        engine === "takumi-wasm-html"
          ? render(takumiInvoiceHtml, options)
          : render(<TakumiInvoice />, options),
      () =>
        engine === "takumi-wasm-html"
          ? render(takumiInvoiceHtml, { ...options, tagged: false })
          : render(<TakumiInvoice />, { ...options, tagged: false }),
    );
    console.log(JSON.stringify(res));
    return;
  }

  if (engine === "react-pdf") {
    const t0 = performance.now();
    const { Document, Font, Page, StyleSheet, Text, View, pdf } =
      await import("@react-pdf/renderer");
    Font.register({
      family: "Inter",
      fonts: [
        { src: fonts.regular, fontWeight: 400 },
        { src: fonts.bold, fontWeight: 700 },
      ],
    });
    const styles = StyleSheet.create({
      page: {
        padding: 36,
        fontSize: 9.75,
        fontFamily: "Inter",
        color: "#111827",
      },
      header: {
        flexDirection: "row",
        justifyContent: "space-between",
        borderBottomWidth: 0.75,
        borderBottomColor: "#d1d5db",
        paddingBottom: 12,
        marginBottom: 12,
      },
      title: { fontSize: 18, fontWeight: 700 },
      row: { flexDirection: "row", paddingVertical: 3 },
      description: {
        flexGrow: 1,
        flexShrink: 1,
        flexBasis: 0,
        paddingRight: 12,
      },
      qty: { width: 24, textAlign: "right" },
      price: { width: 67.5, textAlign: "right" },
      totalRow: {
        flexDirection: "row",
        justifyContent: "space-between",
        borderTopWidth: 0.75,
        borderTopColor: "#d1d5db",
        marginTop: 12,
        paddingTop: 6,
        fontWeight: 700,
      },
      pageNumber: {
        position: "absolute",
        bottom: 15,
        left: 0,
        right: 0,
        textAlign: "center",
        fontSize: 7.5,
        color: "#6b7280",
      },
    });
    function ReactPdfInvoice() {
      return (
        <Document>
          <Page size="A4" style={styles.page}>
            <View style={styles.header}>
              <Text style={styles.title}>Invoice INV-2026-001</Text>
              <Text>Due August 31, 2026</Text>
            </View>
            {items.map((item, i) => (
              <View key={i} style={styles.row} wrap={false}>
                <Text style={styles.description}>{item.description}</Text>
                <Text style={styles.qty}>{item.qty}</Text>
                <Text style={styles.price}>${(item.qty * item.unit).toFixed(2)}</Text>
              </View>
            ))}
            <View style={styles.totalRow}>
              <Text>Total</Text>
              <Text>${total.toFixed(2)}</Text>
            </View>
            <Text
              style={styles.pageNumber}
              render={({ pageNumber, totalPages }: { pageNumber: number; totalPages: number }) =>
                `Page ${pageNumber} of ${totalPages}`
              }
              fixed
            />
          </Page>
        </Document>
      );
    }
    const renderOnce = async (): Promise<Uint8Array> =>
      readStream(await pdf(<ReactPdfInvoice />).toBuffer());
    const res = await measureOne(engine, t0, renderOnce);
    console.log(JSON.stringify(res));
    return;
  }

  if (engine === "puppeteer") {
    const regular = Buffer.from(await Bun.file(fonts.regular).arrayBuffer()).toString("base64");
    const bold = Buffer.from(await Bun.file(fonts.bold).arrayBuffer()).toString("base64");
    const t0 = performance.now();
    const puppeteer = (await import("puppeteer-core")).default;
    const html = `<!doctype html>
<html><head><style>
  @font-face { font-family: Inter; font-weight: 400; src: url(data:font/ttf;base64,${regular}) }
  @font-face { font-family: Inter; font-weight: 700; src: url(data:font/ttf;base64,${bold}) }
  body { margin: 0; }
  ${invoiceCss}
</style></head><body>
  <main>
    <div class="header"><h1>Invoice INV-2026-001</h1><p>Due August 31, 2026</p></div>
    <div class="rows">${invoiceRowsHtml}</div>
    <div class="total"><span>Total</span><span>$${total.toFixed(2)}</span></div>
  </main>
</body></html>`;
    const browser = await puppeteer.launch({
      channel: "chrome",
      headless: true,
    });
    try {
      const renderOnce = async (): Promise<Uint8Array> => {
        const page = await browser.newPage();
        await page.setContent(html, { waitUntil: "load" });
        await page.evaluateHandle("document.fonts.ready");
        const pdfBytes = await page.pdf({
          format: "a4",
          margin: { top: "48px", right: "48px", bottom: "48px", left: "48px" },
          displayHeaderFooter: true,
          headerTemplate: "<span></span>",
          footerTemplate:
            '<div style="width:100%;text-align:center;font-size:10px;color:#6b7280">Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>',
        });
        await page.close();
        return pdfBytes;
      };
      const res = await measureOne(engine, t0, renderOnce);
      console.log(JSON.stringify(res));
    } finally {
      await browser.close();
    }
    return;
  }

  throw new Error(`unknown engine: ${engine}`);
}

const arg = process.argv[2];
if (arg) {
  await runSingle(arg);
} else {
  await interFonts();
  const engines = [
    "takumi-native",
    "takumi-wasm",
    "takumi-native-html",
    "takumi-wasm-html",
    "react-pdf",
    "puppeteer",
  ];
  const all = new Map<string, RunResult[]>(engines.map((e) => [e, []]));
  for (let trial = 0; trial < TRIALS; trial++) {
    for (const engine of engines) {
      const proc = Bun.spawnSync(["bun", import.meta.path, engine], {
        stdout: "pipe",
        stderr: "inherit",
      });
      if (proc.exitCode !== 0) {
        throw new Error(`${engine} failed on trial ${trial + 1}`);
      }
      const line = new TextDecoder().decode(proc.stdout).trim().split("\n").at(-1);
      if (!line) {
        throw new Error(`${engine} produced no output on trial ${trial + 1}`);
      }
      const list = all.get(engine);
      if (list) {
        list.push(parseRunResult(line));
      }
    }
  }
  for (const engine of engines) {
    const rows = all.get(engine) ?? [];
    const first = rows[0];
    if (!first) {
      continue;
    }
    const colds = rows.map((r) => r.coldMs);
    const warms = rows.map((r) => r.warmMedianMs);
    console.log(
      JSON.stringify({
        engine,
        trials: TRIALS,
        coldMedianMs: +median(colds).toFixed(1),
        coldRangeMs: [+Math.min(...colds).toFixed(1), +Math.max(...colds).toFixed(1)],
        warmMedianMs: +median(warms).toFixed(2),
        warmRangeMs: [+Math.min(...warms).toFixed(2), +Math.max(...warms).toFixed(2)],
        bytes: first.bytes,
        untaggedBytes: first.untaggedBytes,
      }),
    );
  }
}
