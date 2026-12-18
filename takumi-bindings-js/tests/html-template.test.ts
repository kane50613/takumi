import { describe, expect, test } from "bun:test";
import { resolveDocument } from "../src/document";
import { html } from "../src/escaped-html";

describe("html", () => {
  test("escapes interpolated text so it cannot add elements", () => {
    const title = `<img src=x onerror="alert('x')"> & more`;

    expect(String(html`<h1>${title}</h1>`)).toBe(
      "<h1>&lt;img src=x onerror=&quot;alert(&#39;x&#39;)&quot;&gt; &amp; more</h1>",
    );
  });

  test("joins nested markup and lists as is", () => {
    const items = ["a", "<b>"].map((item) => html`<li>${item}</li>`);

    // prettier-ignore
    expect(String(html`<ul>${items}</ul>`)).toBe("<ul><li>a</li><li>&lt;b&gt;</li></ul>");
  });

  test("leaves out null, undefined, and booleans, and prints numbers", () => {
    expect(String(html`<p>${null}${undefined}${false}${true}${42}</p>`)).toBe("<p>42</p>");
  });

  test("reaches the renderer as the HTML it stands for", async () => {
    const { node } = await resolveDocument(html`<div>${"<x>"}</div>`);

    expect(node).toBe("<div>&lt;x&gt;</div>");
  });
});

describe("html with nested markup that resolves later", () => {
  test("keeps resolving nested markup whose text arrives later", async () => {
    const later = { isEscaped: true as const, toString: async () => "<b>ready</b>" };
    const { node } = await resolveDocument(html`<div>${later}</div>`);

    expect(node).toBe("<div><b>ready</b></div>");
  });

  test("carries nested markup's callbacks to the document", async () => {
    const appended = Object.assign(new String(""), {
      isEscaped: true as const,
      callbacks: [
        ({ buffer }: { buffer?: [string] }) => {
          if (buffer) {
            buffer[0] += "<i>late</i>";
          }

          return undefined;
        },
      ],
    });
    // prettier-ignore
    const { node } = await resolveDocument(html`<div>x</div>${appended}`);

    expect(node).toBe("<div>x</div><i>late</i>");
  });

  test("carries nested callbacks through nested markup whose text arrives later", async () => {
    const later = { isEscaped: true as const, toString: async () => "<b>ready</b>" };
    const appended = Object.assign(new String(""), {
      isEscaped: true as const,
      callbacks: [
        ({ buffer }: { buffer?: [string] }) => {
          if (buffer) {
            buffer[0] += "<i>late</i>";
          }

          return undefined;
        },
      ],
    });
    // prettier-ignore
    const { node } = await resolveDocument(html`${later}${appended}`);

    expect(node).toBe("<b>ready</b><i>late</i>");
  });

  test("resolving the same markup twice runs its callbacks once each time", async () => {
    const later = { isEscaped: true as const, toString: async () => "<b>ready</b>" };
    const appended = Object.assign(new String(""), {
      isEscaped: true as const,
      callbacks: [
        ({ buffer }: { buffer?: [string] }) => {
          if (buffer) {
            buffer[0] += "<i>late</i>";
          }

          return undefined;
        },
      ],
    });
    // prettier-ignore
    const markup = html`<p>${html`${later}${appended}`}</p>`;

    expect((await resolveDocument(markup)).node).toBe("<p><b>ready</b></p><i>late</i>");
    expect((await resolveDocument(markup)).node).toBe("<p><b>ready</b></p><i>late</i>");
  });
});
