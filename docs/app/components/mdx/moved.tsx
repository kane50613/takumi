"use client";

import { useEffect } from "react";

/** Sends a link to a section that moved, such as `#subsetting`, on to the page `to` that has it now. */
export function Moved({ to, ids }: { to: string; ids: string[] }) {
  useEffect(() => {
    const follow = () => {
      const id = location.hash.slice(1);

      if (ids.includes(id)) {
        location.replace(`${to}#${id}`);
      }
    };

    follow();
    addEventListener("hashchange", follow);

    return () => removeEventListener("hashchange", follow);
  }, [to, ids]);

  return null;
}
