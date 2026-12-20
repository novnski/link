# Reporting security concerns

Please keep vulnerability details private. Avoid public issues, pull requests and attachments that reveal a working reproduction, credentials or personal data.

Use **Report a vulnerability** in [GitHub Security](https://github.com/novnski/link/security) when available. If the private form is unavailable, open a [channel request](https://github.com/novnski/link/issues/new?title=Private%20reporting%20channel%20requested&body=Please%20provide%20a%20private%20reporting%20channel.) with only the prefilled text. Wait for a maintainer to provide a private channel before sending details.

In private, include the affected Link revision, platform, expected behavior, observed impact and a minimal reproduction using a disposable local profile. Use placeholders for credentials, private URLs and identifiers. Limit testing to systems and accounts you own or have explicit permission to test.

If a credential has already been published, revoke or rotate it with the issuer and notify the maintainer privately. Removing a post or commit alone cannot invalidate a credential.

## Review priorities

Current development targets `main`. Call attention to changes affecting the local control API, outbound requests, sandbox boundaries, approval decisions, secret storage and subprocess execution. Security fixes should include an isolated regression journey that can be published safely once a fix is available.
