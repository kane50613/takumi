import type { ReactNode } from "react";
import { SITE_NAME } from "~/layout-config";
import sticker from "../../public/sticker.svg?raw";
import { formatDate, localeOf } from "~/lib/i18n";
import { Mark } from "./mark";

const GAP = 28;

/** A picture in a round frame, and the page's words beside it. A long title takes its room from the description. */
function ShareCard({
  title,
  description,
  lang,
  art,
  colors: { ground, ink, dim },
  children,
}: {
  title: string;
  description?: string;
  lang?: string;
  art: ReactNode;
  colors: { ground: string; ink: string; dim: string };
  children?: ReactNode;
}) {
  const { cardFont } = localeOf(lang);

  return (
    <div
      lang={lang}
      style={{
        display: "flex",
        width: "100%",
        height: "100%",
        padding: GAP,
        backgroundColor: ground,
        color: ink,
        fontFamily: cardFont ? `Geist, ${cardFont}` : "Geist",
      }}
    >
      <div
        style={{
          position: "relative",
          width: 383,
          height: 574,
          flexShrink: 0,
          overflow: "hidden",
          borderRadius: 64,
        }}
      >
        {art}
      </div>
      <div
        style={{
          display: "flex",
          flex: 1,
          minWidth: 0,
          flexDirection: "column",
          padding: "24px 28px 16px 48px",
        }}
      >
        <div
          style={{
            flexShrink: 0,
            fontSize: 76,
            fontWeight: 600,
            lineHeight: 1,
            letterSpacing: "-0.045em",
            textWrap: "balance",
            wordBreak: "keep-all",
            overflowWrap: "break-word",
            lineClamp: 5,
          }}
        >
          {title}
        </div>
        <div
          style={{
            flex: 1,
            minHeight: 0,
            margin: "28px 0 32px",
            color: dim,
            fontSize: 32,
            lineHeight: 1.35,
            lineClamp: "auto",
          }}
        >
          {description}
        </div>
        <div
          style={{
            display: "flex",
            flexShrink: 0,
            alignItems: "flex-end",
            justifyContent: "space-between",
            fontSize: 26,
            lineHeight: 1.35,
          }}
        >
          <div>{children}</div>
          <img src={sticker} alt={SITE_NAME} style={{ height: 60 }} />
        </div>
      </div>
    </div>
  );
}

const PEACH = { ground: "#ffc2a6", ink: "#121212", dim: "#63341f" };
const PINK = { ground: "#ffb0d3", ink: "#121212", dim: "#5c2a41" };

/** The share image of a post. */
export function BlogCard({
  title,
  description,
  authors,
  date,
  tags,
  lang,
}: {
  title: string;
  description: string;
  authors: string[];
  date: Date;
  tags: string[];
  lang?: string;
}) {
  return (
    <ShareCard
      title={title}
      description={description}
      lang={lang}
      colors={PEACH}
      art={<Mark columns={2} />}
    >
      <div style={{ fontWeight: 600 }}>{authors.join(", ")}</div>
      <div style={{ color: PEACH.dim }}>
        {formatDate(lang, date)} · {tags.join(", ")}
      </div>
    </ShareCard>
  );
}

const ARCHES = [
  ["#ff6038", 383],
  ["#ffffff", 255],
  ["#121212", 127],
] as const;

/** The share image of a page in the docs. */
export function DocsCard({
  title,
  description,
  lang,
}: {
  title: string;
  description?: string;
  lang?: string;
}) {
  return (
    <ShareCard
      title={title}
      description={description}
      lang={lang}
      colors={PINK}
      art={
        <div style={{ width: "100%", height: "100%", backgroundColor: "#ffc2a6" }}>
          {ARCHES.map(([color, width]) => (
            <div
              key={color}
              style={{
                position: "absolute",
                bottom: 0,
                left: (383 - width) / 2,
                width,
                height: width * 1.15,
                borderRadius: "999px 999px 0 0",
                backgroundColor: color,
              }}
            />
          ))}
        </div>
      }
    />
  );
}
