import type { ReactNode } from "react";
import { localeOf } from "~/lib/i18n";

/** A line above a translation that was made from an older English text. */
export function OutdatedNotice({
  lang,
  url,
  children,
}: {
  lang: string;
  url: string;
  children?: ReactNode;
}) {
  const { outdated, readEnglish } = localeOf(lang);

  return (
    <>
      <p className="text-sm text-muted-foreground">
        {outdated}{" "}
        <a href={url} hrefLang="en">
          {readEnglish}
        </a>
      </p>
      {children}
    </>
  );
}
