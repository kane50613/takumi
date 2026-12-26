import { Home } from "~/components/home/home";
import { Seo, SiteJsonLd } from "~/components/seo";
import { Site } from "~/components/site";

const TITLE = "Takumi: turn components into images and PDFs";
const DESCRIPTION =
  "Render JSX, HTML, and CSS to PNG, WebP, GIF, SVG, and PDF on your own server or at the edge, without a headless browser.";

export default function HomePage() {
  return (
    <Site>
      <Seo title={TITLE} description={DESCRIPTION} />
      <SiteJsonLd />
      <Home />
    </Site>
  );
}

export async function getConfig() {
  return {
    render: "static" as const,
    autoI18n: false,
  };
}
