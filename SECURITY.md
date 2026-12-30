# Security policy

Report a vulnerability through [GitHub's private form](https://github.com/kane50613/takumi/security/advisories/new), or write to <security@kane.tw>. Please do not open a public issue for it.

A report needs:

- the smallest input that triggers it, and a script that runs it against the latest release from npm or crates.io
- the package and its version
- what you measured, such as the time, the memory or the error

Report one cause at a time. Leave out what you haven't tested. A report without a script that runs is closed without a reply.

If a file is too large for a mail (over 20 MB), send a link to it.

The [threat model](.oss-scanner/threat_model.md) says what counts and how we rate it. Only the latest release gets fixes.
