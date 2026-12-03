# Builds and reviews

## What runs

**CI** runs on pushes to `main`, pull requests, and manual dispatch. The **Rust checks** job runs formatting, Clippy with warnings as errors, and tests for the application and all three independent driver workspaces on Ubuntu x86-64. The app repository includes the driver sources and their lockfiles, so a clean checkout can run the complete replay suite with the read-only, repository-scoped GitHub token. Dependency downloads require internet access.

**Desktop builds** is a manual native test and build matrix. Select **Actions → Desktop builds → Run workflow → hosted** to exercise all six targets. Each job tests on the matching architecture, builds the release executable, uses it to export a synthetic negative, and uploads an artifact retained for seven days. The macOS ZIP contains an ad-hoc-signed development app bundle. Extract the inner tarball on Linux to preserve executable permissions. The Windows artifact contains the executable directly. A successful replay test verifies the software path. Record real scanner compatibility separately.

| Platform | Intel/AMD x86-64 | ARM64 |
| --- | --- | --- |
| macOS | `macos-15-intel` | `macos-15` |
| Windows | `windows-2025` | `windows-11-arm` |
| Linux | `ubuntu-24.04` | `ubuntu-24.04-arm` |

During private development, hosted minutes draw from the organization's included allowance and can incur charges after it is exhausted. Check the Actions budget before dispatching the six-platform matrix. GitHub lists the current machine sizes and billing rules. [Hosted runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)

## PC2021 and mac-mini-m4

At bootstrap GitHub reported zero available repository runners. TerraCraft's PC2021 build environment runs under Linux x86-64 in WSL2/Docker. Its existing registration is for GitLab. The Mac mini has built software with Apple's tools. SilverCraft can use PC2021 for native Linux x86-64 artifacts and mac-mini-m4 for macOS ARM64 once they are registered with GitHub.

| Machine | Required GitHub Actions labels | Build prerequisites |
| --- | --- | --- |
| PC2021 (WSL2) | `self-hosted`, `Linux`, `X64`, `PC2021` | Git, Bash, rustup, GCC, pkg-config, X11, xkbcommon, Wayland and Mesa development headers |
| mac-mini-m4 | `self-hosted`, `macOS`, `ARM64`, `mac-mini-m4` | Git, Bash, rustup, Xcode Command Line Tools |

Use **Settings → Actions → Runners** to confirm both runners are online and labeled. Set the repository Actions variable `SILVERCRAFT_LAB_READY` to `true` after enrollment. On the private default branch, **prefer-lab** then uses the two lab machines and four standard hosted runners. An unset flag, a different branch, or a public repository selects all six hosted runners. If an enrolled machine goes offline, cancel its queued run and dispatch **hosted**. Keep the runner software current for the JavaScript runtime used by GitHub Actions.

Scope each persistent runner to trusted private repositories. Workflow conditions and labels select machines. GitHub runner access settings control who can use them. Before opening SilverCraft to public contributions, remove its access to persistent lab runners. [Runner setup](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/add-runners) · [Runner group access](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/manage-access)

## Code review

The repository configures US English CodeRabbit reviews for ready pull requests. The organization owner can enable the GitHub App for selected repositories and verify that it comments on a pull request. CodeRabbit offers free hosted reviews for public repositories under its open-source plan. For a private repository, check the organization's plan and billing settings before enabling automatic reviews. [GitHub App](https://github.com/apps/coderabbitai) · [CodeRabbit pricing and open-source eligibility](https://www.coderabbit.ai/pricing)

When repository rules are available, configure the default branch to require **Rust checks** and resolved review conversations. The maintainer makes the merge decision. Dependabot groups compatible Cargo updates monthly and separately checks action revisions. Each ecosystem can open one update pull request at a time.

## Funding

SilverCraft's GitHub funding file points to the maintainer's confirmed Ko-fi account, `maierhofertechnology`. To display the **Sponsor** button, enable **Settings → General → Sponsorships** and verify its destination. [Support SilverCraft on Ko-fi](https://ko-fi.com/maierhofertechnology) · [GitHub sponsorship configuration](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/customizing-your-repository/displaying-a-sponsor-button-in-your-repository)
