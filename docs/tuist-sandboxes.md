# Tuist sandboxes

Tuist support is compiled into Athas. The Tuist catalog integration enables the native
providers; it does not download executable plugin code.

Install **Tuist Linux** and/or **Tuist macOS** in Integrations, then choose **Connect Tuist**.
Paste your **Token** and enter the **Account** handle that should own and pay for the
sandboxes. Account tokens need `account:sandboxes:write`. Choose **Save connection** to
check and save the connection. No environment variables or special launch command are needed.

The connection defaults to `https://tuist.dev`. For staging or a self-hosted server, open
**Advanced settings** and change **Server URL**, for example to `https://staging.tuist.dev`.
Only send a token to a server you trust.

Both platforms share this connection. Use **Edit connection** on either integration to
change it; leave Token blank to keep the saved token. Start a new session after changing
the connection. **Remove** disconnects both platforms
from Athas without deleting their sandboxes. The connection uses Athas's secure storage
under `sandbox_tuist`: the OS keychain, with Athas's existing owner-only file fallback when
the keychain is unavailable. The token never goes in project settings.

Tokens are supplied directly; Athas does not refresh a Tuist CLI login session. Replace
an expired token in Integrations and start a new session.

Select **Tuist Linux** or **Tuist macOS** in an ACP session's Environment menu. A new
sandbox uses Tuist's default image for that platform. You can also select an existing
sandbox; paused and archived sandboxes resume with their files. **Stop** pauses the guest
and preserves its storage. Delete it in Tuist when its files are no longer needed.

The workspace is copied before commands and remote changes are copied back for Git
workspaces. Athas's existing sync limits still apply: files over 8 MiB are excluded,
remote deletions are not applied locally, and output appears after a command finishes.
The provider uses detached commands with reconnectable logs, including for long builds.

Only ACP `terminal/create` commands use this sandbox target. Native Codex and Claude CLI
connections do not support it. This is not whole-agent isolation: the agent itself and
its client-side file tools still run locally.

The macOS provider supports `xcodebuild` and `xcrun simctl` through remote commands.
It does not add a simulator video preview, interactive simulator controls, port forwarding,
or an image/Xcode version picker.
