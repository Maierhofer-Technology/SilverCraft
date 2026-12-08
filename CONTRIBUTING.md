# Contributing to SilverCraft

Help preserve film with older scanners. A USB identification report, an independently decoded test image, or a reproducible hardware observation is as welcome as a Rust patch. Use the public issue forms and submit pull requests with the evidence another contributor needs to reproduce your result.

## Offer access to a scanner

Tell us which scanner and test host you can make available through the [hardware access form](https://github.com/Maierhofer-Technology/SilverCraft/issues/new?template=hardware-access.yml). For clean-room development, an observer records the operation, device response, firmware, and uncertainty. An implementer works from the resulting behavior description and independently created fixtures.

Start with an operator-run test on your own bench. For an interactive session, we can discuss a short-lived authenticated overlay to a dedicated test computer with the scanner attached. The owner would approve operations and retain physical control and the ability to disconnect. Agree on participants, test media, and which redacted observations may be shared before connecting.

## Choose one task

Open an issue with the expected result and a way to test it. Use **Scanner observation** for hardware evidence. Use **Bug, feature, or development task** for problems and small changes. For the first milestone, useful contributions include identifying a firmware variant, testing a replay export on ARM Windows, and comparing source samples with values decoded by a second TIFF reader.

Record only data you are entitled to share. For a USB observation, record the printed model, USB IDs, host OS, and the operation you performed. Include firmware and media type when known. Remove device serial numbers, personal file paths, and images of identifiable people. Cite public specifications by section and observations by evidence ID or issue. Keep vendor code, disassembly, firmware blobs, and third-party backend implementations outside the implementation tree and implementation prompts.

Keep private photographs, scans, and all derived previews local. Use synthetic fixtures or approved public images in repositories, issues, pull requests, CI logs and artifacts, and releases. Keep physical test images in the ignored `local-captures/` directory. [Project instructions](AGENTS.md#private-photographs-and-scans)

## Develop and verify

Clone the repository and create a topic branch from `main`. The app checkout includes its pinned scanner sources. Review the project instructions before working with hardware, changing exports, or adding a dependency. [Project instructions](AGENTS.md)

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
cargo run --locked -- export-replay sample.tif
```

Use a new filename for each export. A replay run exercises the file pipeline. A hardware claim also needs the scanner model, evidence of the operation, and its result. For a change to the shared scanner contract or a backend, open an issue here first. The maintainer coordinates the canonical driver repository and the app's pinned copy.

Each directory under `drivers/` is a separate Cargo workspace. Repeat the three Rust checks from the affected driver directory to run its own unit tests. CI checks the app and all three driver workspaces on each change.

## Working with an AI coding assistant

1. **Triage.** The maintainer selects a milestone issue, identifies the affected repository, and writes one acceptance test. Keep one device operation or export behavior per issue so a reviewer can reproduce it.
2. **Implement.** Give the assistant the issue, allowed evidence, and test command. Keep unrelated source trees and private material out of its context. Ask for the smallest patch, the exact commands it ran, and any unverified claims.
3. **Review.** Open a draft pull request and link the issue. When ready, run CI and request review. Resolve each material automated finding by fixing the issue or explaining the observed behavior. An independent reviewer or assistant can compare the patch against the acceptance test without editing the implementation.
4. **Merge and record.** The maintainer reviews the diff and the evidence, then merges. Link hardware results and follow-up issues to the milestone. If the change spans a driver and the app, merge the driver first and reference its exact commit from the app.

Write issues, comments, code, and documentation in US English. Keep test results reproducible for someone who owns a different machine. Build controls, runner setup, and the CodeRabbit integration are documented in the CI guide. [CI guide](docs/ci.md)

## Run one issue through the local AI workflow

Pick an open milestone issue. The following example prepares a work item, starts a local coding agent, and requests an independent review of its changes. It uses your existing GitHub and Codex sign-ins. To use the desktop agent, paste the generated brief into a chat for the topic branch. Agents get one issue per run. A hardware issue can yield a documented bench experiment until measured data are available.

```sh
git switch -c work/issue-3
python3 tools/issue-brief.py 3 > /tmp/silvercraft-issue-3.txt && codex exec --sandbox workspace-write - < /tmp/silvercraft-issue-3.txt
codex review --uncommitted
```

Review the diff and run the checks above. Commit and push the topic branch, then open a draft PR using the repository template. Link the original issue with its acceptance evidence. The maintainer reviews the result before merge. For physical observations, perform the experiment outside the agent run and share the sanitized result. GitHub hosts the task queue and checks. The local coding agent uses the account and limits under which you start it.
