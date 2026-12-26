"use client";

import type { FocusEvent, ReactNode } from "react";

/** Full-screen panels that cover each other. Scrolls to a covered one when the keyboard reaches it. */
export function Deck({ children }: { children: ReactNode }) {
  const follow = ({ target, currentTarget }: FocusEvent<HTMLElement>) => {
    const panel = target.closest<HTMLElement>(".panel");

    // A covered panel counts as in view, so the browser does not scroll to it.
    if (
      panel &&
      target.matches(":focus-visible") &&
      getComputedStyle(panel).position === "sticky"
    ) {
      const top = currentTarget.getBoundingClientRect().top + scrollY;
      const index = [...currentTarget.children].indexOf(panel);

      scrollTo({ top: top + index * panel.offsetHeight });
    }
  };

  return <div onFocus={follow}>{children}</div>;
}
