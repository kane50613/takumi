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

    // Stacked panels need no help, since the browser scrolls to what has focus.
    if (
      panel &&
      stage &&
      target.matches(":focus-visible") &&
      getComputedStyle(stage).position === "sticky"
    ) {
      const top = currentTarget.getBoundingClientRect().top + scrollY;

      scrollTo({ top: top + Number(panel.dataset.panel) * stage.clientHeight * zoom });
    }
  };

  return (
    <div className={className} style={style} onFocus={follow}>
      {children}
    </div>
  );
}
