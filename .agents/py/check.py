"""agent-check: before the merge (step 5), or when Olex says "check": runs the full checks (the
full-check hook) once on <branch>'s newest commit and marks the commit checked for agent-merge.
On the PC it checks out <branch> in the repo and posts its result on the feature's PR, like
agent-build pc; in CI it runs fallback.yml with checks only; in the cloud session (repos with a
cloud-setup hook) it runs them there.

Usage:
  agent-check pc <branch>      on the PC, in D:\\dev\\<repo>
  agent-check ci <branch>      in the cloud, in CI
  agent-check cloud <branch>   in the cloud session itself
  agent-check auto <branch> --pc-online|--pc-offline   ends "use-pc", or "pc-offline"
"""

import time

from core import Ctx, Finish, die

USAGE = "Usage: agent-check pc|ci|cloud <branch> | agent-check auto <branch> --pc-online|--pc-offline"
PC_STEPS = ["Queue", "Prepare", "Full checks", "Mark checked"]


def run(c, args):
    mode = args[0] if args else ""
    branch = args[1] if len(args) > 1 else ""
    c.mode = mode
    out_file = c.build_dir / "logs" / "full-check-output.txt"
    if mode == "auto":
        if not branch:
            die(USAGE)
        mode = c.pick_mode(branch, args[2] if len(args) > 2 else "", "checks")
        c.mode = mode

    if mode in ("ci", "cloud"):
        if not branch:
            die(USAGE)
        c.git("fetch", "origin", branch, msg=f"Couldn't fetch {branch}.")
        if mode == "cloud":
            c.git("checkout", branch, msg=f"Couldn't check out {branch}.")
            c.git("merge", "--ff-only", f"origin/{branch}", msg=f"Couldn't check out {branch}.")
            c.require_feature_branch()
        else:
            # CI checks what's pushed: no checkout, so Pipe can start them while the PC builds.
            if branch == "main":
                die("On main: run this on a feature branch.")
            c.branch = branch
            c.head = f"origin/{branch}"
        c.count_rounds(c.branch)
        c.warn_own_checks()
        sha = c.git("rev-parse", c.head)
        if c.checked(sha):
            c.status(f"✅ Full checks already passed at {sha[:7]}.")
            raise Finish("done", f"The full checks already passed at {sha[:7]}.")
        if mode == "cloud":
            if not (c.hooks / "cloud-setup").exists():
                die("This repo doesn't run in the cloud session (no .agents/hooks/cloud-setup): use agent-check ci.")
            if not (c.repo / ".github" / "workflows" / "cloud-publish.yml").exists():
                die("This branch has no .github/workflows/cloud-publish.yml: merge main into it, then run agent-check again.")
            c.status("🔎 Running the full checks in the cloud session (CI minutes saved).")
            if not c.source_hook_env("cloud-setup"):
                die("The cloud-setup hook failed (see the log).")
            if not c.run_hook("full-check", out_file):
                c.status(f"❌ Full checks failed at {sha[:7]}.")
                c.checks_failed(f"Full checks failed at {sha[:7]}.", *c.tail,
                                "Fix them, build again (step 3), then run agent-check again.")
            ok, url = c.cloud_publish(f"check-{sha[:7]}-{int(time.time())}", "check")
            if not ok:
                die(f"Full checks passed, but marking {sha[:7]} checked failed: {url}")
            c.status(f"✅ Full checks passed in the cloud session at {sha[:7]}.")
            raise Finish("done", f"Full checks passed in the cloud session at {sha[:7]}.", "agent-merge can merge it now.")
        ok, run_id, url = c.run_fallback(checks=True)
        if not ok:
            c.status(f"❌ Full checks failed in CI at {sha[:7]}: [CI run]({url})")
            failed = c.failed_steps(run_id)
            c.ci_tail(run_id)
            c.checks_failed(f"Full checks failed in CI at {sha[:7]}: {url}", f"Failed: {failed}", *c.tail,
                            "Fix them, build again (step 3), then run agent-check again.")
        c.status(f"✅ Full checks passed in CI at {sha[:7]}.")
        raise Finish("done", f"Full checks passed in CI at {sha[:7]}: {url}", "agent-merge can merge it now.")

    if mode != "pc":
        die(USAGE)
    # First check out the branch in the repo (where the builds ran, so the checks reuse their
    # build outputs), then run the branch's own agent-check.
    if branch:
        c.branch = branch
        c.git("fetch", "origin", branch, msg=f"Couldn't fetch {branch}.")
        c.start_record("checks", PC_STEPS)
        c.checkout_branch(branch)
        c.hand_on("check", "pc")

    import os
    c.branch = os.environ.get("PIPE_BRANCH") or os.environ.get("AGENT_BRANCH", "")
    c.report = lambda text: c.report_pr("PC full checks", text)
    c.count_rounds(c.branch)
    c.start_record("checks", PC_STEPS)
    c.take_lock(c.git("rev-parse", "--short=7", "HEAD"))
    c.step("Prepare")
    c.warn_own_checks()
    c.sha = c.git("rev-parse", "HEAD")
    commit = c.sha[:7]
    c.set_record(commit=commit)
    c.step("Prepare", "done")
    if c.checked(c.sha):
        c.status(f"✅ Full checks already passed at {commit}.")
        raise Finish("done", f"The full checks already passed at {commit}.")
    c.status("🔎 Running the full checks before the merge.")
    if not c.run_hook("full-check", out_file, step="Full checks"):
        c.status(f"❌ Full checks failed at {commit}.")
        c.checks_failed(f"Full checks failed at {commit}.", *c.tail,
                        "Fix them, build again (step 3), then run agent-check again.")
    c.step("Mark checked")
    if not c.mark_checked(c.sha, "Passed on the PC"):
        die(f"Full checks passed, but marking {commit} checked on GitHub failed.")
    c.status(f"✅ Full checks passed at {commit}.")
    raise Finish("done", f"Full checks passed at {commit}. agent-merge can merge it now.")


def main(args):
    ctx = Ctx("agent-check")
    ctx.main(lambda: run(ctx, args))
