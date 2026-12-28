import { OG_IMAGE, SITE_NAME, SITE_URL } from "~/layout-config";

const HOME_URL = `${SITE_URL}/`;

function JsonLd({ data }: { data: object }) {
  return (
    <script type="application/ld+json" dangerouslySetInnerHTML={{ __html: JSON.stringify(data) }} />
  );
}

// https://developers.google.com/search/docs/appearance/site-names
export function SiteJsonLd() {
  const data = {
    "@context": "https://schema.org",
    "@graph": [
      {
        "@type": "WebSite",
        "@id": `${HOME_URL}#website`,
        name: SITE_NAME,
        url: HOME_URL,
        publisher: { "@id": `${HOME_URL}#organization` },
      },
      {
        "@type": "Organization",
        "@id": `${HOME_URL}#organization`,
        name: SITE_NAME,
        url: HOME_URL,
        logo: `${SITE_URL}/logo.svg`,
        sameAs: ["https://github.com/kane50613/takumi", "https://x.com/kanewang_"],
      },
    ],
  };

  return <JsonLd data={data} />;
}

// https://developers.google.com/search/docs/appearance/structured-data/article
export function PostJsonLd({
  title,
  description,
  url,
  date,
  authors,
  lang,
}: {
  title: string;
  description?: string;
  url: string;
  date?: Date;
  authors: { name: string; url?: string }[];
  lang?: string;
}) {
  const data = {
    "@context": "https://schema.org",
    "@type": "BlogPosting",
    headline: title,
    description,
    inLanguage: lang ?? "en",
    datePublished: date?.toISOString(),
    author: authors.map(({ name, url }) => ({ "@type": "Person", name, url })),
    publisher: { "@id": `${HOME_URL}#organization` },
    image: `${SITE_URL}${url}.webp`,
    mainEntityOfPage: `${SITE_URL}${url}`,
  };

  return <JsonLd data={data} />;
}

export function Seo({
  title,
  description,
  image = OG_IMAGE,
}: {
  title: string;
  description: string | undefined;
  image?: string;
}) {
  return (
    <>
      <title>{title}</title>
      <meta property="og:title" content={title} />
      <meta property="og:image" content={image} />
      <meta property="og:image:width" content="1200" />
      <meta property="og:image:height" content="630" />
      <meta property="og:image:alt" content={`${title} — ${SITE_NAME}`} />
      {description && (
        <>
          <meta name="description" content={description} />
          <meta property="og:description" content={description} />
        </>
      )}
      <meta name="twitter:image" content={image} />
    </>
  );
}
