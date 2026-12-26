import { SITE_NAME } from "~/layout-config";
import sticker from "../../public/sticker.svg?raw";
import { formatDate, localeOf } from "~/lib/i18n";
import { Mark } from "./mark";

const DIM = "#b3adab";

/** The share image of a post. A long title takes its room from the description. */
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
  const { cardFont } = localeOf(lang);

  return (
    <div
      lang={lang}
      style={{
        display: "flex",
        width: "100%",
        height: "100%",
        backgroundColor: "#0e0e0e",
        color: "white",
        fontFamily: cardFont ? `Geist, ${cardFont}` : "Geist",
      }}
    >
      <div style={{ width: 420, height: 630, flexShrink: 0 }}>
        <Mark columns={2} />
      </div>
      <div
        style={{
          display: "flex",
          flex: 1,
          minWidth: 0,
          flexDirection: "column",
          padding: "52px 56px 48px",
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
            color: DIM,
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
          <div>
            <div style={{ fontWeight: 600 }}>{authors.join(", ")}</div>
            <div style={{ color: DIM }}>
              {formatDate(lang, date)} · {tags.join(", ")}
            </div>
          </div>
          <img src={sticker} alt={SITE_NAME} style={{ height: 60 }} />
        </div>
      </div>
    </div>
  );
}
