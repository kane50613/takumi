/** What the downloads of one render may hold together, as the CLI's `MAX_TOTAL_BYTES` allows a page. */
const maxTotalBytes = 256 * 1024 * 1024;

const maxConcurrentDownloads = 16;

/**
 * The downloads of one render: how many bytes they may still take, and which wait for others to
 * end.
 *
 * @internal
 */
export class DownloadTotal {
  private readonly maxBytes: number;
  private bytes = 0;
  private running = 0;
  private readonly waiting: (() => void)[] = [];

  /** A caller that lets one file hold more, with `maxBytes`, lets all of them hold that much. */
  constructor(maxFileBytes = 0) {
    this.maxBytes = Math.max(maxTotalBytes, maxFileBytes);
  }

  /** Counts `bytes` that arrived, throwing once the downloads hold too many. */
  add(bytes: number): void {
    this.bytes += bytes;

    if (this.bytes > this.maxBytes) {
      throw new Error(`Downloads of one render exceed ${this.maxBytes} bytes`);
    }
  }

  /** Runs `download` once fewer than 16 others run. */
  async run<T>(download: () => Promise<T>): Promise<T> {
    if (this.running < maxConcurrentDownloads) {
      this.running++;
    } else {
      await new Promise<void>((resolve) => this.waiting.push(resolve));
    }

    try {
      return await download();
    } finally {
      const next = this.waiting.shift();

      if (next) {
        next();
      } else {
        this.running--;
      }
    }
  }
}
