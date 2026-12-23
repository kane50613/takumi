"use client";

import { useState } from "react";

const COMMAND = "bun add takumi-js";

export function InstallCommand() {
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
      className="h-11 cursor-pointer font-mono text-[0.9375rem] hover:text-primary"
    >
      {copied ? "Copied" : COMMAND}
    </button>
  );
}
