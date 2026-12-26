import { LazyPlayground } from "~/components/playground/lazy-playground";
import { Seo } from "~/components/seo";
import { Site } from "~/components/site";

const TITLE = "Playground · Takumi";
const DESCRIPTION =
  "Try Takumi in your browser. Edit JSX templates and preview images, SVG, animations, and PDF documents with WebAssembly.";

export default function Playground() {
  return (
    <Site>
      <Seo title={TITLE} description={DESCRIPTION} />
      <h1 className="sr-only">Playground</h1>
      <LazyPlayground />
    </Site>
  );
}

export async function getConfig() {
  return {
    render: "static" as const,
    autoI18n: false,
  };
}
