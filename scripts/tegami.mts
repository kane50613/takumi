import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { $, YAML } from "bun";
import {
  tegami,
  type BumpType,
  type PackageOptions,
  type TegamiPlugin,
  type WorkspacePackage,
} from "tegami";
import { createCli } from "tegami/cli";
import { cargo } from "tegami/plugins/cargo";
import { github } from "tegami/plugins/github";

// tegami serializes changelogs/manifests in a style `bun fmt` rejects; reformat
// before the github plugin stages and commits the version branch.
const format: TegamiPlugin = {
  name: "format",
  enforce: "pre",
  async applyCliDraft() {
    await $`bun fmt --no-script`.quiet();
  },
};

// tegami silently skips a changelog whose frontmatter has no `packages` map.
const requirePackages: TegamiPlugin = {
  name: "require-packages",
  async init() {
    const files = (await readdir(this.changelogDir)).filter((file) => file.endsWith(".md"));
    const unlisted: string[] = [];

    for (const file of files) {
      const content = await readFile(join(this.changelogDir, file), "utf8");
      const frontmatter = /^---\r?\n(.+?)\r?\n---/s.exec(content)?.[1];
      const data: unknown = frontmatter ? YAML.parse(frontmatter) : null;
      const packages = data instanceof Object && "packages" in data ? data.packages : null;

      if (!(packages instanceof Object) || Object.keys(packages).length === 0) unlisted.push(file);
    }

    if (unlisted.length > 0) {
      throw new Error(`List the bumped packages under \`packages\` in ${unlisted.join(", ")}`);
    }
  },
};

const refreshLockfile: TegamiPlugin = {
  name: "refresh-lockfile",
  async applyCliDraft() {
    await $`bun install`.quiet();
    await $`cargo update --workspace`.quiet();
  },
};

type ReleaseGroup = "takumi" | "takumi-pdf" | "takumi-paint" | "takumi-cli";

const releaseGroups: [ReleaseGroup, string[]][] = [
  [
    "takumi",
    [
      "npm:takumi-js",
      "npm:@takumi-rs/core",
      "npm:@takumi-rs/helpers",
      "npm:@takumi-rs/wasm",
      "npm:@takumi-rs/image-response",
      "cargo:takumi",
    ],
  ],
  // One version, so the `/Producer` the crate writes matches the npm package a
  // reader installed.
  ["takumi-pdf", ["npm:takumi-pdf", "cargo:takumi-pdf"]],
  ["takumi-paint", ["npm:takumi-paint"]],
  [
    "takumi-cli",
    [
      "cargo:takumi-cli",
      "npm:@takumi-rs/cli",
      "npm:@takumi-rs/cli-darwin-arm64",
      "npm:@takumi-rs/cli-darwin-x64",
      "npm:@takumi-rs/cli-linux-arm64",
      "npm:@takumi-rs/cli-linux-x64",
      "npm:@takumi-rs/cli-win32-arm64",
      "npm:@takumi-rs/cli-win32-x64",
    ],
  ],
];

const packages = Object.fromEntries(
  releaseGroups.flatMap(([group, names]) =>
    names.map((name): [string, PackageOptions<ReleaseGroup>] => [name, { group }]),
  ),
);

// Skip versionless dependents (private examples, docs, templates); only real
// `dependencies` bumps propagate.
const bumpDep = ({
  dependent,
  kind,
}: {
  dependent: WorkspacePackage;
  kind: string;
}): BumpType | false => (dependent.version && kind === "dependencies" ? "patch" : false);

// v2 releases from its own branch beside the v3 alpha on master, each with its own version PR.
const versionPr =
  process.env.GITHUB_REF_NAME === "v2"
    ? { base: "v2", branch: "tegami/version-packages-v2" }
    : { base: "master" };

// Every group releases from master as a v3 prerelease under npm's `alpha` dist-tag, so no stable
// release depends on an alpha one. Stable releases ship from the v2 branch.
const prerelease = "alpha";

const paper = tegami({
  plugins: [
    requirePackages,
    format,
    refreshLockfile,
    github({ repo: "kane50613/takumi", versionPr }),
    cargo({ updateLockFile: true, bumpDep }),
  ],
  groups: {
    takumi: { syncBump: true, syncGitTag: true, prerelease },
    "takumi-pdf": { syncBump: true, prerelease },
    "takumi-paint": { syncBump: true, prerelease },
    "takumi-cli": { syncBump: true, syncGitTag: true, prerelease },
  },
  packages,
  npm: {
    client: "bun",
    updateLockFile: true,
    bumpDep,
    trustedPublish: { provider: "github", workflow: "ci.yml" },
  },
});

void createCli(paper).parseAsync();
