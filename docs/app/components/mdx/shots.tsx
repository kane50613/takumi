import type { ReactNode } from "react";

/** Share images side by side: two, or rows of three. */
export function Shots({ children }: { children: ReactNode }) {
  return (
    <figure className="not-prose grid gap-3 sm:grid-cols-2 sm:has-[>:nth-child(3)]:grid-cols-3">
      {children}
    </figure>
  );
}

export function Shot({ src, alt }: { src: string; alt: string }) {
  return (
    <img
      src={src}
      alt={alt}
      width={1200}
      height={630}
      loading="lazy"
      className="h-auto w-full outline -outline-offset-1 outline-foreground/10"
    />
  );
}
