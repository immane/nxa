# nxa MXC component v1.1.0

Separate Windows x64 component for the nxa Windows Beta desktop workspace.
This release is independent of the nxa application releases, and the base
Windows package does not bundle MXC.

## Asset

- `nxa-mxc-1.1.0-x86_64-pc-windows-msvc.zip` (4,483,093 B), SHA-256
  `d68b7f612d9c73da85a42f91a20321d4c3c3499c72cdc74162be44d5bfcfc228`
- `nxa-mxc-1.1.0-x86_64-pc-windows-msvc.zip.sha256`

The ZIP contains the pinned Microsoft MXC SDK v1.1.0 x64 executor
`wxc-exec.exe` (SHA-256
`6d466c6b0109bab4bcace6738e11f886d801ea977346db49707488fcbd3afc8a`), the
upstream MIT `LICENSE.md`, and a provenance and file-digest `manifest.json`.
It is built from the
[Microsoft npm archive](https://registry.npmjs.org/@microsoft/mxc-sdk/-/mxc-sdk-1.1.0.tgz)
with `scripts/package-windows-mxc.py`. Do not substitute Microsoft's
different `mxc-release-binaries.zip` executor.

nxa downloads this exact tag and asset, verifies the embedded archive
digest before parsing it, and installs it privately under
`Local AppData\nxa\mxc-runtime-1.1.0`. This is not a source release.
