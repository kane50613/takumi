// Keeps one GitHub issue for each gap Context7 finds in the docs, and tells Context7 how an issue was closed.
// https://context7.com/docs/library-owners
import { $ } from "bun";

type Gap = {
  id: string;
  revision: string;
  page: string | null;
  title: string | null;
  summary: string;
  lastReportedAt: string;
};
type Issue = {
  number: number;
  state: "OPEN" | "CLOSED";
  stateReason: string;
  closedAt: string | null;
  body: string;
};

const LABEL = "docs-gap";
const dryRun = process.argv.includes("--dry-run");
const library = process.env["GITHUB_REPOSITORY"] ?? "kane50613/takumi";

async function context7<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(`https://context7.com/api/v2/teamspaces${path}`, {
    ...init,
    headers: {
      authorization: `Bearer ${process.env["CONTEXT7_API_KEY"]}`,
      "content-type": "application/json",
    },
    signal: AbortSignal.timeout(30_000),
  });
  if (!response.ok) {
    throw new Error(`Context7 answered ${response.status}: ${await response.text()}`);
  }
  return response.json();
}

async function act(what: string, command: () => Promise<unknown>): Promise<void> {
  console.log(what);
  if (!dryRun) {
    await command();
  }
}

/** Text written elsewhere, which must not mention people or hold comments. */
const plain = (text: string): string =>
  text
    .replace(/`[^`]*`|@/g, (part) => (part === "@" ? "@\u200b" : part))
    .replaceAll("<!--", "")
    .replace(/\s+/g, " ")
    .trim();

const decide = (issue: Issue, gap: Gap, status: "resolved" | "ignored"): Promise<void> =>
  act(`${status} on Context7: #${issue.number}`, () =>
    context7(gapsPath, {
      method: "PATCH",
      body: JSON.stringify({ id: gap.id, status, revision: gap.revision }),
    }),
  );

const marker = (gap: Gap): string => `<!-- context7:${gap.id} -->`;

const { teamspaces } = await context7<{ teamspaces: { id: string }[] }>("");
const gapsPath = `/${teamspaces[0]?.id}/libraries/${library}/improve`;
const { issues: gaps, total } = await context7<{
  issues: Gap[];
  total: number;
}>(`${gapsPath}?limit=100`);
const issues: Issue[] =
  await $`gh issue list --repo ${library} --label ${LABEL} --state all --limit 1000 --json number,state,stateReason,closedAt,body`.json();

// Context7 reads this branch, so a fix on `master` answers nobody before it moves.
const releasedAt: string = (
  await $`gh api ${`repos/${library}/activity?ref=refs/heads/released&per_page=1`} --jq .[0].timestamp`.text()
).trim();

for (const gap of gaps) {
  const issue = issues.find(({ body }) => body.includes(marker(gap)));

  if (!issue) {
    const title = `Docs: ${plain(gap.title ?? gap.summary.split(/[.,]/)[0] ?? gap.summary)}`;
    const page = gap.page ? `Page: \`${gap.page.replaceAll("`", "")}\`\n\n` : "";
    const body = `${plain(gap.summary)}\n\n${page}${marker(gap)}`;
    await act(`open: ${title}`, () =>
      $`gh issue create --repo ${library} --label ${LABEL} --label documentation --title ${title} --body ${body}`.quiet(),
    );
  } else if (issue.state === "CLOSED" && issue.stateReason === "NOT_PLANNED") {
    await decide(issue, gap, "ignored");
  } else if (issue.closedAt && issue.closedAt < releasedAt && releasedAt < gap.lastReportedAt) {
    await act(`reopen #${issue.number}`, () =>
      $`gh issue reopen ${issue.number} --repo ${library}`.quiet(),
    );
  } else if (issue.closedAt && issue.closedAt < releasedAt) {
    await decide(issue, gap, "resolved");
  }
}

if (total <= gaps.length) {
  for (const issue of issues) {
    if (issue.state === "OPEN" && !gaps.some((gap) => issue.body.includes(marker(gap)))) {
      await act(`close #${issue.number}, no longer reported`, () =>
        $`gh issue close ${issue.number} --repo ${library}`.quiet(),
      );
    }
  }
}
