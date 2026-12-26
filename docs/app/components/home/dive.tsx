"use client";

import type { CSSProperties, FocusEvent, ReactNode } from "react";

/** Scrolls to a panel when the keyboard reaches its link. `zoom` is the screens between two. */
export function Dive({
  zoom,
  className,
  style,
  children,
}: {
  zoom: number;
  className: string;
  style: CSSProperties;
  children: ReactNode;
}) {
  const follow = ({ target, currentTarget }: FocusEvent<HTMLElement>) => {
    const panel = target.closest<HTMLElement>("[data-panel]");
    const stage = currentTarget.firstElementChild;

    if (panel && stage && target.matches(":focus-visible")) {
      const top = currentTarget.getBoundingClientRect().top + scrollY;
      const isStacked = getComputedStyle(stage).position !== "sticky";

      scrollTo({ top: top + Number(panel.dataset.panel) * innerHeight * (isStacked ? 1 : zoom) });
    }
  };

  return (
    <div className={className} style={style} onFocus={follow}>
      {children}
    </div>
  );
}
