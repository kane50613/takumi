"use client";

import { useState } from "react";
import { cn } from "~/lib/utils";

const COMMAND = "bun add takumi-js";

export function InstallCommand({ className }: { className?: string }) {
  const [copied, setCopied] = useState(false);

  return (
    <button
      type="button"
      aria-label={copied ? "Copied" : `Copy ${COMMAND}`}
      onClick={async () => {
        await navigator.clipboard.writeText(COMMAND);
        setCopied(true);
        setTimeout(() => setCopied(false), 1600);
      }}
      className={cn(
        "h-12 min-w-[13.5rem] cursor-pointer rounded-full px-6 font-mono text-[0.9375rem] outline-offset-4 transition-colors duration-150 focus-visible:outline-2",
        className,
      )}
    >
      {copied ? "Copied" : COMMAND}
    </button>
  );
}
