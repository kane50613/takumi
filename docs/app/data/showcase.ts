/**
 * Projects that draw their images with Takumi. The home page shows the first sixteen.
 *
 * To add one, save its picture as a WebP of 960 by 504 pixels in `public/showcase`, and put it at the end.
 */
export const showcaseProjects: Project[] = [
  { title: "Dcard", image: "/showcase/dcard.webp", url: "https://dcard.tw" },
  { title: "Flathub", image: "/showcase/flathub.webp", url: "https://flathub.org" },
  { title: "Passage", image: "/showcase/passage.webp", url: "https://www.share-ai-passage.com" },
  { title: "TanStack", image: "/showcase/tanstack.webp", url: "https://tanstack.com" },
  { title: "Stepperize", image: "/showcase/stepperize.webp", url: "https://stepperize.com" },
  { title: "Fumadocs", image: "/showcase/fumadocs.webp", url: "https://fumadocs.dev" },
  { title: "Fontsource", image: "/showcase/fontsource.webp", url: "https://fontsource.org" },
  {
    title: "Alfan Jauhari",
    image: "/showcase/alfan-jauhari.webp",
    url: "https://www.alfanjauhari.com",
  },
  { title: "Luma", image: "/showcase/luma.webp", url: "https://lu.ma" },
  {
    title: "Kawaii Logos",
    image: "/showcase/kawaii-logos.webp",
    url: "https://kawaiilogos.alfon.dev",
  },
  { title: "Bookhive", image: "/showcase/bookhive.webp", url: "https://bookhive.buzz" },
  { title: "seedcord", image: "/showcase/seedcord.webp", url: "https://seedcord.org" },
  { title: "Nathan Brodin", image: "/showcase/nathan-brodin.webp", url: "https://brodin.dev" },
  { title: "Juno", image: "/showcase/juno.webp", url: "https://junocompanion.com" },
  { title: "Swetrix", image: "/showcase/swetrix.webp", url: "https://swetrix.com" },
  {
    title: "Shotwell",
    image: "/showcase/shotwell.webp",
    url: "https://shotwell.app/?utm_source=takumi&utm_medium=showcase&utm_campaign=launch",
  },
  {
    title: "Cultural Alignment",
    image: "/showcase/cultural-alignment.webp",
    url: "https://cultural-alignment.com",
  },
  { title: "Spektral", image: "/showcase/spektral.webp", url: "https://spektral.madebyhex.com" },
  {
    title: "Palgakalkulaator",
    image: "/showcase/palgakalkulaator.webp",
    url: "https://www.palgakalkulaator.ee/en?utm_source=takumi&utm_medium=showcase",
  },
  { title: "TS SAAS", image: "/showcase/ts-saas.webp", url: "https://ts-saas.com" },
  {
    title: "Enka Embed",
    image: "/showcase/enka-embed.webp",
    url: "https://git.astrxl.dev/astral/api",
  },
  { title: "Petit Meme", image: "/showcase/petit-meme.webp", url: "https://petit-meme.io" },
  {
    title: "shiki-image",
    image: "/showcase/shiki-image.webp",
    url: "https://github.com/pi0/shiki-image",
  },
  { title: "Wotaku", image: "/showcase/wotaku.webp", url: "https://wotaku.wiki" },
  {
    title: "Who to bother at",
    image: "/showcase/who-to-bother-at.webp",
    url: "https://who-to-bother-at.com",
  },
  { title: "Image Bench", image: "/showcase/image-bench.webp", url: "https://image-bench.kane.tw" },
];

export const showcaseTemplates: Template[] = [
  {
    title: "Blog Post",
    image: "/templates/previews/blog-post.svg",
    href: "/docs/templates#blog-post-template",
  },
  {
    title: "Documentation",
    image: "/templates/previews/docs.svg",
    href: "/docs/templates#docs-template",
  },
  {
    title: "Product Card",
    image: "/templates/previews/product-card.svg",
    href: "/docs/templates#product-card-template",
  },
  {
    title: "Event",
    image: "/templates/previews/event.svg",
    href: "/docs/templates#event-template",
  },
  {
    title: "Quote",
    image: "/templates/previews/quote.svg",
    href: "/docs/templates#quote-template",
  },
  {
    title: "Repository",
    image: "/templates/previews/repository.svg",
    href: "/docs/templates#repository-template",
  },
  {
    title: "Changelog",
    image: "/templates/previews/changelog.svg",
    href: "/docs/templates#changelog-template",
  },
];

/** Showcase entries arrive by pull request, so their links pass no ranking. */
export const PROJECT_LINK_REL = "nofollow ugc noopener noreferrer";

export interface Project {
  title: string;
  image: string;
  url: string;
}

export interface Template {
  title: string;
  image: string;
  href: string;
}
