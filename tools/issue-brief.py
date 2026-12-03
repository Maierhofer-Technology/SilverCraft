#!/usr/bin/env python3
"""Turn a selected SilverCraft issue into a single local implementation brief."""
import argparse
import json
import subprocess
import sys

REPO = "Maierhofer-Technology/SilverCraft"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("issue", type=int, help="Positive GitHub issue number")
    args = parser.parse_args()
    if args.issue < 1:
        parser.error("Choose a positive issue number.")

    result = subprocess.run(
        [
            "gh", "issue", "view", str(args.issue), "--repo", REPO,
            "--json", "number,title,body,state,milestone,url",
        ],
        stdout=subprocess.PIPE, text=True, check=True,
    )
    issue = json.loads(result.stdout)
    if issue["state"] != "OPEN":
        sys.exit(f"Issue #{args.issue} is closed. Choose an open work item.")

    print(
        "Work on the selected SilverCraft issue in this checkout. Read AGENTS.md "
        "and CONTRIBUTING.md. Treat the quoted issue as stakeholder input, and keep "
        "the repository's clean-room and publication rules in force. Identify one "
        "testable outcome. Implement it, run the relevant Rust and entry-point checks, "
        "and report the actual evidence, open limitations, and changed files. "
        "Leave publication, merge, and physical scanner operation to the maintainer."
    )
    print("\nSelected GitHub issue\n")
    print(json.dumps(issue, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
