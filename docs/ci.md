# Builds and reviews

The maintainer selected standard GitHub-hosted runners for the private prototype. The lab enrollment instructions below are for a later change.

## What runs

**CI** runs on pushes to `main`, pull requests, and manual dispatch. The **Rust checks** job runs formatting, Clippy with warnings as errors, and tests for the application and all three independent driver workspaces on Ubuntu x86-64. The app repository includes the driver sources and their lockfiles, so a clean checkout can run the complete replay suite with the read-only, repository-scoped GitHub token. Dependency downloads require internet access.

**Desktop builds** is a manual native test and build matrix. Select **Actions → Desktop builds → Run workflow → hosted** to exercise all six targets. Each job tests on the matching architecture, builds the release executable, uses it to export a synthetic negative, and uploads an artifact retained for seven days. The macOS ZIP contains an ad-hoc-signed development app bundle. Extract the inner tarball on Linux to preserve executable permissions. The Windows artifact contains the executable directly. A successful replay test verifies the software path. Record real scanner compatibility separately.

| Platform | Intel/AMD x86-64 | ARM64 |
| --- | --- | --- |
| macOS | `macos-15-intel` | `macos-15` |
| Windows | `windows-2025` | `windows-11-arm` |
| Linux | `ubuntu-24.04` | `ubuntu-24.04-arm` |

During private development, standard runners draw from the organization's included compute allowance. The organization had a zero-dollar Actions overage budget with a hard stop when the prototype was set up. A job may stop at the limit. Check the current budget before dispatching the matrix. [Hosted runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) · [Plan allowances](https://docs.github.com/en/billing/reference/product-usage-included)

## Package a release

Push the reviewed commit and its matching version tag. Dispatch **Desktop builds** on that tag with hosted machines and `publish_release=true`. The release job checks the tag and Cargo version, packages all six native artifacts, and verifies all uploaded SHA-256 digests before publishing in the SilverCraft repository. Download the matching architecture and verify it against `SHA256SUMS`. The current Intel Mac uses `x86_64-apple-darwin`.

The matrix creates macOS DMGs with an Applications link, per-user NSIS Windows installers, native-architecture Debian packages, and portable archives. The app update dialog follows the stable SilverCraft release channel and verifies the installer digest before offering it. [SolidCraft release workflow reference](https://github.com/tangency-labs/solidcraft/blob/main/docs/releasing.md)

In the standalone reflecta driver repository, push a `vX.Y.Z` tag that matches the driver's Cargo version. Dispatch **Native scanner workers** on that tag with `publish_release=true`. The workflow builds all six workers and verifies their checksums before publishing. SilverCraft v0.1.1 continues to use its original release feed. [reflecta RPS 10M releases](https://github.com/Maierhofer-Technology/reflecta-rps10m/releases)

If a published worker is faulty, withdraw its release to prevent new installs after clients refresh. Publish a verified copy of the last known-good source under a higher patch version using the same workflow. Ask affected users to update the driver and reopen the affected scanner tabs so they use the corrected worker. Existing tabs retain the worker they already opened. The package manager verifies the selected release asset's digest, version, and protocol. Workflow review and publication remain maintainer responsibilities.

## Review and merge

Open a pull request against `main`. GitHub requests the maintainer through `CODEOWNERS`. The maintainer merges after **Rust checks** passes and review conversations are resolved. CodeRabbit provides review feedback. When it does not start automatically, comment `@coderabbitai review` on the pull request.

## PC2021 and mac-mini-m4

At bootstrap GitHub reported zero available repository runners. TerraCraft's PC2021 build environment runs under Linux x86-64 in WSL2/Docker. Its existing registration is for GitLab. Both machines were reachable by SSH. PC2021's dedicated WSL service account requires its own access. The Mac mini's existing login is a personal administrator account, so a separate standard build account or prepared VM is needed there. SilverCraft can use PC2021 for native Linux x86-64 artifacts and mac-mini-m4 for macOS ARM64 once they are registered with GitHub.

| Machine | Required GitHub Actions labels | Build prerequisites |
| --- | --- | --- |
| PC2021 (WSL2) | `self-hosted`, `Linux`, `X64`, `PC2021` | Git, Bash, rustup, GCC, pkg-config, X11, xkbcommon, Wayland and Mesa development headers |
| mac-mini-m4 | `self-hosted`, `macOS`, `ARM64`, `mac-mini-m4` | Git, Bash, rustup, Xcode Command Line Tools |

Use **Settings → Actions → Runners** to confirm both runners are online and labeled. Set the repository Actions variable `SILVERCRAFT_LAB_READY` to `true` after enrollment. On the private default branch, **prefer-lab** then uses the two lab machines and four standard hosted runners. An unset flag, a different branch, or a public repository selects all six hosted runners. If an enrolled machine goes offline, cancel its queued run and dispatch **hosted**. Keep the runner software current for the JavaScript runtime used by GitHub Actions.

Scope each persistent runner to trusted private repositories. Workflow conditions and labels select machines. GitHub runner access settings control who can use them. Before opening SilverCraft to public contributions, remove its access to persistent lab runners. [Runner setup](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/add-runners) · [Runner group access](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/manage-access)

### Register a machine

Sign in to a dedicated standard build account or isolated VM with the prerequisites listed above. Open **New self-hosted runner** in SilverCraft's repository settings and select **Linux / x64** on PC2021 or **macOS / ARM64** on the Mac mini. Use GitHub's displayed download, checksum, and extraction commands in a new directory owned by the build account. GitHub supplies a short-lived registration token. In that directory, run the following in Bash and enter the token at the hidden prompt. [SilverCraft runner settings](https://github.com/Maierhofer-Technology/SilverCraft/settings/actions/runners/new)

```bash
case "$(uname -sm)" in
  "Linux x86_64") machine_label=PC2021 ;;
  "Darwin arm64") machine_label=mac-mini-m4 ;;
  *) echo "Unexpected runner platform" >&2; exit 1 ;;
esac
read -rsp 'Repository registration token: ' registration_token && echo
./config.sh --unattended --url https://github.com/Maierhofer-Technology/SilverCraft \
  --token "$registration_token" --name "silvercraft-$machine_label" \
  --labels "$machine_label" --work _work
unset registration_token
./run.sh
```

Confirm the runner is **Idle** in the repository settings. For persistent operation, stop the foreground process and install its service under the same standard account. On a systemd Linux host the administrator can install and start that service. On macOS follow the user LaunchAgent steps from the runner directory. [GitHub runner service instructions](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/configure-the-application)

## Code review

The repository configuration enables US English CodeRabbit reviews on draft and ready pull requests. The organization installs the GitHub App with access to the SilverCraft repository. Verify a completed review on the pull request's current head commit before merging. Look for CodeRabbit's submitted review or its check marked **Finished**. A skipped or rate-limited review can still create a check run. CodeRabbit offers free hosted reviews for public repositories under its open-source plan. [GitHub App](https://github.com/apps/coderabbitai) · [CodeRabbit pricing and open-source eligibility](https://www.coderabbit.ai/pricing)

Use the **Fix comments** action to let CodeRabbit address review findings on a pull request. `@coderabbitai fix comments stacked pr` requests a separate follow-up pull request where the repository's plan supports it. Review the resulting changes and CI before merging. Unattended Triage repair uses Coding Agent access and agent credits. [Fix comments](https://docs.coderabbit.ai/finishing-touches/autofix) · [Coding Agent billing](https://docs.coderabbit.ai/code/access-and-billing#free-turns)

When repository rules are available, configure the default branch to require **Rust checks** and resolved review conversations. The maintainer makes the merge decision. Dependabot groups compatible Cargo updates monthly and separately checks action revisions. Each ecosystem can open one update pull request at a time.

## Funding

SilverCraft's GitHub funding file points to the maintainer's confirmed Ko-fi account, `maierhofertechnology`. GitHub's repository funding API returned the same destination after the first push. The repository's **Settings → General → Sponsorships** controls the **Sponsor** button. [Support SilverCraft on Ko-fi](https://ko-fi.com/maierhofertechnology) · [GitHub sponsorship configuration](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/customizing-your-repository/displaying-a-sponsor-button-in-your-repository)
