# Security policy

## Reporting a vulnerability

Please report security problems privately, not in public issues. Use the
repository's private vulnerability reporting ("Report a vulnerability" on the
Security tab). Include the Seek version, Windows version, steps to reproduce
and the impact you expect.

You should get an acknowledgement within 7 days. Fixes for confirmed issues
are released as soon as practical, with credit to the reporter unless they
prefer otherwise.

## Supported versions

Only the latest release receives security fixes.

## Scope

In scope: anything that lets Seek expose data to someone who should not see
it, read or index protected locations, run code without an explicit user
choice, crash or hang on crafted input (file names, index or settings files,
window messages), or that weakens Windows' own protections.

Out of scope: attacks that already require running code as the same user,
and physical access to an unlocked session.

The design and its known limits are described in
[docs/THREAT_MODEL.md](docs/THREAT_MODEL.md).

## Verifying downloads

Every release lists SHA-256 hashes in `SHA256SUMS.txt`:

```powershell
Get-FileHash .\Seek-0.1.0-setup-x64.exe -Algorithm SHA256
```

On Linux, macOS or Git Bash, `sha256sum -c SHA256SUMS.txt` checks all files.

Release binaries are currently **not code-signed**. Signing support is
prepared in the build scripts and will be used once a certificate is
available; until then no artifact is described as signed.
