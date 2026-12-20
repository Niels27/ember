# Security policy

## Reporting a vulnerability

Please report it privately through
[GitHub's report form](https://github.com/Niels27/ember/security/advisories/new), not in a public issue.
Include the version, what happens, and the steps to reproduce it.

Only the latest release gets fixes.

## Scope

- A settings file that makes Ember run code, load files or write outside the places listed under "Security and
  privacy" in the [README](README.md#security-and-privacy).
- Any network request made by Ember itself.
- A release file that does not match its attestation or `SHA256SUMS.txt`.
