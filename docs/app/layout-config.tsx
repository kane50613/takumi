import type { BaseLayoutProps } from "fumadocs-ui/layouts/shared";

export const SITE_URL = "https://takumi.kane.tw";

// docs/public/images/twitter-images symlinks example/twitter-images/output.
export const OG_IMAGE = `${SITE_URL}/images/twitter-images/og-image.png`;

export const SITE_NAME = "Takumi";

export const baseOptions = {
  githubUrl: "https://github.com/kane50613/takumi",
  nav: {
    title: <img src="/sticker.svg" alt="Takumi" className="h-8 w-fit" height={210} width={530} />,
  },
} satisfies BaseLayoutProps;
