import type { ReactNode } from "react";
import { cn } from "~/lib/utils";

/** One card at the size of a share image. */
function Shot({ src, alt }: { src: string; alt: string }) {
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

/** Two cards to compare. */
export function Pair({ children }: { children: ReactNode }) {
  return <figure className="not-prose grid gap-4 sm:grid-cols-2">{children}</figure>;
}

export function PairCard({
  src,
  alt,
  children,
}: {
  src: string;
  alt: string;
  children: ReactNode;
}) {
  return (
    <div>
      <Shot src={src} alt={alt} />
      <p className="mt-2 text-sm text-muted-foreground">{children}</p>
    </div>
  );
}

export function Faults({ children }: { children: ReactNode }) {
  return (
    <figure>
      <ul className="not-prose grid grid-cols-2 gap-x-4 gap-y-7 sm:grid-cols-3">{children}</ul>
    </figure>
  );
}

/** A broken card, and what gave it away: each of `by` with whether it did. */
export function Fault({
  src,
  by,
  children,
}: {
  src: string;
  by: Record<string, boolean>;
  children: string;
}) {
  return (
    <li>
      <Shot src={src} alt="" />
      <p className="mt-2 text-sm leading-snug font-medium">{children}</p>
      <ul className="mt-1 flex flex-wrap gap-x-3 text-sm">
        {Object.entries(by).map(([name, found]) => (
          <li key={name} className={cn(found ? "text-primary" : "text-muted-foreground")}>
            {found ? "✓" : "✗"} {name}
          </li>
        ))}
      </ul>
    </li>
  );
}
