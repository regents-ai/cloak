"""Find this job's build from a successful verification push in the same repository."""

import hashlib
import json
import os
import subprocess


def api(path):
    output = subprocess.check_output(["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/{path}"], timeout=15)
    return json.loads(output)


def previous_run(name):
    repository = os.environ["GITHUB_REPOSITORY"]
    workflow = os.environ["GITHUB_WORKFLOW_REF"].removeprefix(repository + "/").split("@")[0]
    for artifact in api(f"artifacts?name={name}&per_page=10")["artifacts"]:
        source = artifact.get("workflow_run") or {}
        if artifact["expired"] or artifact["name"] != name or source.get("head_branch") != "feat/gpui-verify":
            continue
        if str(source["head_repository_id"]) != os.environ["GITHUB_REPOSITORY_ID"]:
            continue
        run = api(f"runs/{source['id']}")
        if (run["event"] == "push" and run["path"] == workflow and run["conclusion"] == "success"
                and run["head_sha"] == source["head_sha"] and run["head_repository"]["full_name"] == repository):
            return run["id"]
    return ""


def main():
    compiler = subprocess.check_output(["rustc", "-Vv"])
    inputs = ["RUNNER_OS", "RUNNER_ARCH", "ImageOS", "ImageVersion", "BUILD_HASH"]
    image = "\n".join(os.environ.get(k, "") for k in inputs)
    digest = hashlib.sha256(compiler + image.encode()).hexdigest()
    name = f"rust-{os.environ['JOB_KEY']}-{digest}"
    try:
        run = previous_run(name)
    except (subprocess.SubprocessError, OSError, KeyError, TypeError, ValueError):
        print("Build lookup unavailable. Building from source.")
        run = ""
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        print(f"name={name}", file=output)
        print(f"run={run}", file=output)


if __name__ == "__main__":
    main()
