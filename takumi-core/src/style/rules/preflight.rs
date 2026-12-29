/// Whether the Tailwind v4 entry point `target` brings Preflight, or `None` when `target` is not one.
/// <https://tailwindcss.com/docs/preflight#disabling-preflight>
pub(super) fn tailwind_entry_preflight(target: &str) -> Option<bool> {
  match target.strip_prefix("tailwindcss")? {
    "" | "/index" | "/index.css" | "/preflight" | "/preflight.css" => Some(true),
    "/theme" | "/theme.css" | "/utilities" | "/utilities.css" => Some(false),
    _ => None,
  }
}

/// [Tailwind's Preflight](https://github.com/tailwindlabs/tailwindcss/blob/main/packages/tailwindcss/preflight.css),
/// without the rules for form controls, pseudo-elements, `abbr[title]`, and `summary`.
pub(super) const PREFLIGHT_CSS: &str = r"
@layer base {
  *,
  ::before,
  ::after {
    box-sizing: border-box;
    margin: 0;
    padding: 0;
    border: 0 solid;
  }

  :root {
    line-height: 1.5;
    tab-size: 4;
  }

  hr {
    height: 0;
    color: inherit;
    border-top-width: 1px;
  }

  h1, h2, h3, h4, h5, h6 {
    font-size: inherit;
    font-weight: inherit;
  }

  a {
    color: inherit;
    text-decoration: inherit;
  }

  b, strong {
    font-weight: bolder;
  }

  code, kbd, samp, pre {
    font-size: 1em;
  }

  small {
    font-size: 80%;
  }

  sub, sup {
    font-size: 75%;
    line-height: 0;
    position: relative;
    vertical-align: baseline;
  }

  sub {
    bottom: -0.25em;
  }

  sup {
    top: -0.5em;
  }

  table {
    text-indent: 0;
    border-color: inherit;
    border-collapse: collapse;
  }

  ol, ul, menu {
    list-style: none;
  }

  img, svg {
    display: block;
    vertical-align: middle;
  }

  img {
    max-width: 100%;
    height: auto;
  }

  [hidden]:where(:not([hidden='until-found'])) {
    display: none !important;
  }
}
";
