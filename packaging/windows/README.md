# Windows x64 portable package

From a clean checkout on native Windows x64, with Python 3.11+, CMake,
Visual Studio C++ build tools and the native Rust MSVC toolchain:

```powershell
python -B packaging/windows/build.py --fetch-build-sdk --output-dir dist
```

This builds the launcher and `windows-beta` multicall CLI from the same Git
revision with a static C runtime, then writes a versioned ZIP and SHA-256
sidecar. The CLI uses the size-focused `release-package` Cargo profile and
records it in the manifest; the desktop launcher keeps its native Release
build. `--fetch-build-sdk` downloads and verifies the fixed Microsoft
WebView2 **build SDK** from NuGet; it does not install or download
Evergreen Runtime, MXC, or any other runtime component. For an offline
build, use `--offline --webview2-sdk-archive <path-to-nupkg>` with cached
Cargo dependencies. The pinned SDK is `1.0.4314.35`.

The ZIP contains `nxa.exe` (desktop) and `nxa-cli.exe` (console), a file manifest with the build
revision and SDK pin, NXA's license, the WebView2 Loader license and
notices, and `START-HERE.txt`. It ships neither MXC, Evergreen Runtime
nor a loader DLL. The script does not run the built application or
publish anything.

Open `nxa.exe` from Explorer, or run `.\nxa-cli.exe tui`, `server`, or
`headless` from PowerShell in the extracted directory. The desktop launcher
uses `nxa-cli.exe server` as its owned backend. Standalone `server` defaults
to `--tools none` (no workspace tools or project roots); on Windows, enabling
workspace tools requires `--tools real --strict-tools --tools-root DIR` with
its authentication token. TUI uses its own executable over private stdio; it
does not offer the App/Server's Windows Beta MXC mode.
Use `/connect` in the packaged terminal or configure providers in the desktop
App. History uses the checkout's private revision-6 store; `nxa-cli.exe
sessions --project DIR` inspects or prunes records without MXC. An explicit
`NXA_CONFIG` file is read-only. The Unix configuration wizard is not shipped
on Windows.

The **Windows port** workflow can also be run manually with
`package_desktop=true` to build and upload `nxa-windows-beta-x64` as a CI
artifact, not a public Release. Download the ZIP and checksum from that
artifact for the combined Windows acceptance. `package.py` is the lower
level packer for already-staged matching binaries and Loader notices.

The **Windows native synthetic tests (x64)** CI job runs against disposable local
fixtures without the real MXC archive. Use `verify_mxc_release=true` in the
same workflow to verify the published pinned MXC Release asset, its private
installation and offline reuse. The opt-in job does not launch MXC or
replace the packaged desktop acceptance. macOS/Linux CI still runs the
synthetic archive verifier tests, not the real-asset check.

The regular NTFS suite covers revision-6 publication. Select
`probe_replace_metadata=true` to also run the three strict `ReplaceFileW`
metadata controls. These have known DACL failures and still block the
experimental existing-file replacement path. A regular CI pass does not
qualify that path for use.

## Desktop shell development

`workspace_view.cpp` is the WebView2 window layer, not an application
entry point. It requests the installed Evergreen Runtime, uses the x64
static loader, and permits top-level navigation only to the assigned
NXA HTTP loopback origin. It blocks frames, new windows, external
protocols, downloads, and permission grants. It exposes no host objects.

On Windows, use MSVC x64 and point CMake to an extracted
[`Microsoft.Web.WebView2` SDK](https://www.nuget.org/packages/Microsoft.Web.WebView2),
not the runtime:

```powershell
cmake -S packaging/windows -B target/windows-desktop -A x64 `
    -DNXA_WEBVIEW2_SDK=C:/path/to/extracted-sdk
cmake --build target/windows-desktop --config Release --target nxa
```

This produces the `nxa.exe` launcher on native Windows. For local development,
build its matching console executable from the same revision and stage it as
`nxa-cli.exe` beside the launcher:

```powershell
cargo build -p nxa-cli --release --target x86_64-pc-windows-msvc --locked --features windows-beta
Copy-Item target/x86_64-pc-windows-msvc/release/nxa.exe target/windows-desktop/Release/nxa-cli.exe
```

Use `build.py` for the portable release instead of these development commands.

On first launch, the desktop creates or reuses `%USERPROFILE%\nxa-workspace`
without opening the folder picker. Use **Open Project…** in the tray to
switch. After the workspace loads, the launcher remembers the selected path
in `HKCU\Software\nxa\StartupWorkspace`. If the saved folder is missing,
choose the default workspace or select another folder. The launcher never
recreates a missing custom project.

The launcher asks the sibling Server for
`--windows-beta` explicitly. An unavailable or invalid MXC component blocks
startup; a pre-Beta read/list Server is not a substitute. Missing
Evergreen Runtime prompts for the official download page only. The
launcher never installs it or falls back to opening the workspace in a
regular browser. Process start, login and stop run off the window thread.

Windows Beta registers `host_read`, `host_list`, `host_search`,
`host_write`, and `host_exec`. The Web app can browse project files with
`@` and preview project-relative images. Search scans bounded UTF-8 text
for a literal, case-sensitive match; large trees can return truncated
results. In the desktop app, **Auto in project** runs PowerShell
through MXC and lets `host_write` create new files without per-call prompts.
The standalone strict Server still asks. **Read only** blocks file
creation and commands for that task. `host_write` accepts
relative slash-separated paths with an ASCII filename and an existing
parent directory. It never overwrites an existing entry. `host_patch`
is not registered.
The [NTFS replacement acceptance gate](../../docs/tasks/16-windows-native-port.md#b-implement-ntfs-tools-and-shared-path-identity)
requires a commit that refuses stale targets and preserves supported file
metadata. PowerShell can modify files within its MXC grants; those edits
do not provide that file-tool guarantee.

`nxa-tray` supplies the Windows notification icon and menu. The icon is the
existing green `>` from `docs/icons/nxa-icon.ico`, embedded in the final
executable rather than packaged as a loose runtime file. Closing the
workspace hides it while the tray is available. Use **Open nxa** to
restore it, **Open Project…** or **Restart Service** to change the owned
Server after confirmation, or **Quit nxa** to stop it and exit. The service
log item is disabled. If Explorer restarts and the icon cannot be restored,
the window is shown again.

The workspace header replaces the native title and menu bars. The three
buttons beside **Connected** minimize, maximize/restore, and close to tray;
the free space in the header can be dragged or double-clicked. Check those
actions, edge resizing, and a maximized window above the taskbar during
native acceptance. The WebView bridge has only these window actions and
accepts them only from the owned loopback origin.

`nxa-owned-server` starts the trusted package's sibling `nxa-cli.exe server`
without a shell or PATH lookup. It holds the package directory chain and
the image during launch, passes a fresh bearer through the child's private
stdin, and never puts it in an argument, environment variable, URL or log.
With `NXA_WINDOWS_DESKTOP_HANDOFF=2` and `--port 0`, the Server emits a
bounded `NXA_DESKTOP_READY_V2 <port>` record and the path of its bound
owner-only WebView2 profile on its stdout pipe. Version 1 (port only)
remains for the native Server fixture; the launcher requires version 2.
The owner accepts readiness only from its child and never adopts an
existing listener. It issues a one-use login via loopback HTTP without a
proxy or redirects. Only the one-use code goes in the workspace URL
fragment.

The child is assigned to a kill-on-close Windows job at creation. Before
restarting, confirm the owned Server exited; this is not confirmation of
graceful tool cancellation or descendant request cleanup. Validate the
combined launcher and MXC job behavior on Windows before shipping. The
current owner does not capture service logs; the window reports startup
and runtime failures without exposing child output.

Review WebView2's system policy overrides before release. The window
layer refuses inherited environment overrides and checks that the
created environment reports the expected private profile. No build step
installs WebView2 on the user's machine.

On a fresh profile, check the native startup screen before the workspace
appears. Confirm the default folder opens without a picker. Switch to a
disposable project, quit and reopen, then quit and rename the project to
check the missing-folder prompt. Check that cancelling the picker leaves
the saved choice intact.
The MXC hint describes a possible first download; the moving bar shows
activity, not a measured download percentage. Check **Try again** after a
startup failure and verify that the WebView appears only after navigation.

The pinned MXC GitHub Release asset is published as
[`mxc-component-v1.1.0`](https://github.com/immane/nxa/releases/tag/mxc-component-v1.1.0).
Keep MXC separate and run the
[combined native acceptance](../../docs/tasks/16-windows-native-port.md#separate-mxc-component-for-windows-beta)
from the packaged `nxa.exe` once both binaries are ready. Installer
format, upgrades, uninstall, and signing are separate release work.

### Test provider without a real account

The Windows WebView's **Connected** badge means the app reached its own
Server, not an upstream provider. The fixture uses an explicitly supplied
configuration and no real account.

With MXC ready, on the Windows test machine run:

```powershell
python -B packaging/windows/acceptance_provider.py 'C:\path\to\extracted\package'
```

Use **Open Project…** in the tray to choose the disposable folder printed
by the script before sending any fixture commands. Select the
`nxa-windows-fixture` model. It accepts only synthetic requests on loopback,
needs no account, leaves your real provider config alone, and never executes
the proposed commands itself.

1. Send `hello` and look for the synthetic provider's reply.
2. Select **Read only** and send `fixture create`. Verify `host_write`
   is denied without an approval card and `fixture-native-write.txt` is
   absent. Select **Auto in project** and send it again. Verify no
   approval card appears and the new file contains `synthetic native write`.
3. Send `fixture overwrite`. Verify `host_write` reports an existing
   destination and leaves the original bytes intact. Neither check should
   propose or invoke PowerShell.
4. Select **Read only** and send `fixture write`. Verify `host_exec` is
   denied without an approval card and `fixture-write.txt` is absent.
   Select **Auto in project** and send the same prompt. Verify it runs
   without an approval card, reports `fixture created`, and creates the
   marker in the disposable checkout.
5. In **Auto in project**, send `fixture cancel`. Wait for
   `fixture-cancel-ready.txt` and cancel while the command is running.
   Verify `fixture-cancel-late.txt` is still absent after the command
   would have finished.
6. Send `fixture protected`. Without an approval card, the result should
   report `protected open denied` without disclosing the sentinel.
7. Send `fixture search`. Check only `fixture-example.txt` matches and
   `.env` is not listed. Type `@` to browse the project, then clear the
   draft and send `fixture image`; check the green square appears.
8. Delete the synthetic conversations from the sidebar if you do not want
   to keep their recorded history. Select **Quit nxa** in the tray; the
   helper removes the disposable checkout after the launcher exits.

These checks cover provider selection, automatic dispatch, Read only,
cancellation, native no-clobber file creation, and an MXC command write.
They do not validate standalone Server approval, cloud HTTPS, upstream
credentials, or network policy for command descendants. Revision-6 session
persistence and maintenance CLI acceptance are covered separately by the
native tests; hardware power-loss durability is not proven by process-kill
tests, and packaged desktop acceptance requires the separate MXC component.

### Try a real HTTPS model

Windows uses Schannel and the Windows trust store (TLS 1.2 or later).
There is no OpenSSL executable, certificate bypass, or credential-bearing
redirect. Provider requests use direct TCP (not the Windows HTTP proxy)
and are separate from the MXC tool-network setting.

1. Start `nxa.exe` normally, without `NXA_CONFIG`, and select a disposable
   checkout.
2. Open **Settings → Providers**. Pick a provider preset or enter a custom
   endpoint. Choose **Save API key locally**, enter your key, and save the provider.
3. Under **Models**, add the vendor model ID and select that model. Leave
   the optional display name blank and verify the picker shows the ID. Send
   a plain message and verify a streamed reply. Use a separate disposable
   model entry to check ID editing and deletion without modifying the working
   model.
4. Choose **Quit nxa** from the tray, reopen the app, and verify the model
   still replies without re-entering the key. The key field stays blank
   when editing: leave it blank to keep the key or enter a new key to
   rotate it.
5. In a disposable project, request a read and a PowerShell command that
   writes one synthetic file. In **Auto in project**, verify it runs without
   an approval card and produces only the intended project output. Real
   providers may charge for these requests.

The app saves credential references in the provider configuration and
keys in a separate map within its private Windows settings snapshot.
No key is returned by the settings API, exported in provider JSON, or
put into command environments. The store is outside the checkout, uses
an owner-only NTFS ACL, and is **not** encrypted or isolated from other
programs running as the same Windows user. Saved keys require HTTPS or
HTTP to a literal loopback address (such as `127.0.0.1` or `::1`).
Removing the last reference removes the key from the live store; this
does not securely erase NTFS history or backups. Helpers and plugins
remain unavailable in this Beta slice.

### Conversation history

The packaged Windows Beta enables private revision-6 history by default.
Refreshing the page or relaunching into the same checkout automatically
opens the last viewed saved session, including when the new Server uses a
different port. Selecting **New session** clears the last-view selection. If
the previous model is unavailable or not remembered by the new WebView
origin, select a model before sending another message.

History is scoped to the verified NTFS checkout identity, not a project
label, and kept outside the project in the current user's private Local
AppData. The desktop handoff, TUI, direct `nxa-cli.exe headless --stdio
--history-default --tools-root DIR`, and standalone Server `--history-default
--tools-root DIR` (with `--tools real --strict-tools`) opt-in share the same
checkout store. The TUI requires no
configuration for a valid workspace and rejects `session.source = "local"`
or custom shared paths. There is no arbitrary `--session-store`, `--history
DIR`, or Unix `--store` path on Windows. Different sessions can be written
by different processes; at most one open writer owns a session.

Inspection and maintenance use the verified project:

```powershell
$cli = '.\nxa-cli.exe'
$project = 'C:\path\to\checkout'
& $cli sessions list --project $project --limit 50 --json
& $cli sessions records SESSION_ID --project $project --after 0 --limit 50 --json
& $cli sessions delete-records SESSION_ID --project $project --seq 12,15 --dry-run
```

List/records/dry-run are read-only and never create or repair storage. Apply
requires a terminal confirmation or `--yes --if-version` with the exact
returned version (`GENERATION:OFFSET:w6-...`). Exit codes are 0 success,
1 refusal/storage failure, 2 invalid usage. Deletion is logical removal; it
is not secure erasure. Whole-session deletion remains available from the
authorized Web/TUI controls, not as partial deletion.

There is no product quota on saved sessions or history size; crossing 256
MiB in one log only emits an advisory warning. Restore shows recorded history
without replaying commands, resuming a killed run, or restoring approvals;
an unsubmitted composer draft is not saved. Old, mixed or unsupported Windows
snapshot/legacy layouts are refused without modification. Close all clients,
back up the old store if needed, and reset/remove it manually; there is no
converter or importer, and `history.import` returns `migration-required`. Old
builds do not understand revision 6; downgrading can strand or corrupt
history.
Deleting history is not secure erasure of NTFS backups or media.

For package acceptance, run the loopback provider helper with `--relaunch`
and leave a synthetic conversation open. Refresh and confirm its history
is visible. Quit from the tray, confirm the same checkout reopens, and
check that the conversation opens without picking it from the sidebar.
Finally open a different disposable checkout and confirm the thread is
neither opened nor listed there.

### Supply a read-only provider file instead

Use a JSON file **outside** the checkout and a credential environment
variable if you do not want the app to persist the key. For example,
replace the endpoint and model name with values your service supports:

```json
{
  "revision": 2,
  "providers": [{
    "id": "cloud",
    "display_name": "Cloud model",
    "adapter": "direct",
    "protocol": "chat_completions",
    "endpoint": "https://api.openai.com/v1",
    "credential": {"env": "NXA_PROVIDER_KEY"},
    "default_model": "your-model-id"
  }],
  "models": [{"id": "cloud-model", "provider": "cloud", "name": "your-model-id"}]
}
```

Set `NXA_CONFIG` to that file for a read-only override: the app will not
edit it or fall back to managed settings if it cannot be read. To import
it as the initial private configuration instead (without storing the
key), initialize it once. This refuses if a managed configuration
already exists:

```powershell
.\nxa-cli.exe server --initialize-windows-config C:\path\to\provider.json --tools-root C:\path\to\checkout
```

From the extracted application folder, inject the key for this launch:

```powershell
$env:NXA_CONFIG = 'C:\path\to\provider.json' # Omit this when using the initialized private copy.
$key = Read-Host -AsSecureString 'Provider API key'
try {
    $env:NXA_PROVIDER_KEY = [Net.NetworkCredential]::new('', $key).Password
    Start-Process -FilePath (Join-Path $PWD 'nxa.exe')
} finally {
    Remove-Item Env:NXA_PROVIDER_KEY -ErrorAction SilentlyContinue
    $key.Dispose()
}
```

For environment-backed credentials, launch from the same configured
PowerShell environment each time; a later Explorer double-click does not
inherit the key from that shell.

If startup fails before opening the workspace, validate the config
without a provider request or MXC launch:

```powershell
.\nxa-cli.exe server --windows-beta --tools real --strict-tools --tools-root C:\path\to\checkout --check-config
```
