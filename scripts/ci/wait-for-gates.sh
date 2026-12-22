#!/usr/bin/env bash
# Wait for every job of ci.yml (the workflow named `gates`) on one commit, and succeed only if the whole
# run succeeded. publish.yml runs this before it logs in to GHCR, so no image is pushed from a commit whose
# gates are red, cancelled or missing (the run for 50410b55, 2026-12-20, published `:latest` with the
# `drawing-at-scale` job red). `needs:` cannot reach across workflow files; this reads the other workflow's
# run through the API instead, and fails closed: no run found, a run that is not finished in time, or any
# conclusion but `success` all stop the publish.
#
#   GH_TOKEN=... REPO=owner/name SHA=<40 hex> scripts/ci/wait-for-gates.sh
#
# Optional: WORKFLOW (default ci.yml), POLL_SECONDS (30), NONE_SECONDS (how long to wait for the run to
# appear, default 900), MAX_SECONDS (how long to wait for it to finish, default 5400).
set -euo pipefail

: "${REPO:?REPO (owner/name) is required}"
: "${SHA:?SHA (the commit) is required}"
WORKFLOW="${WORKFLOW:-ci.yml}"
POLL="${POLL_SECONDS:-30}"
NONE_MAX="${NONE_SECONDS:-900}"
MAX="${MAX_SECONDS:-5400}"
case "$SHA" in *[!0-9a-f]* | "") echo "wait-for-gates: SHA must be hex" >&2; exit 2 ;; esac

start=$(date +%s)
while :; do
  # The newest run of the workflow for exactly this commit, from a push (not a pull request's merge ref).
  run=$(gh api "repos/$REPO/actions/workflows/$WORKFLOW/runs?head_sha=$SHA&event=push&per_page=20" \
    --jq '[.workflow_runs[] | select(.head_sha == "'"$SHA"'")] | sort_by(.created_at) | last // empty
          | "\(.id) \(.status) \(.conclusion // "none") \(.html_url)"')
  elapsed=$(( $(date +%s) - start ))
  if [ -z "$run" ]; then
    if [ "$elapsed" -ge "$NONE_MAX" ]; then
      echo "wait-for-gates: no $WORKFLOW run for $SHA after ${elapsed}s: refusing to publish" >&2
      exit 1
    fi
    echo "wait-for-gates: no $WORKFLOW run for $SHA yet (${elapsed}s)"
  else
    read -r id status conclusion url <<<"$run"
    if [ "$status" = completed ]; then
      if [ "$conclusion" = success ]; then
        echo "wait-for-gates: every gate passed on $SHA ($url)"
        exit 0
      fi
      echo "wait-for-gates: the gates on $SHA ended '$conclusion': refusing to publish ($url)" >&2
      gh api "repos/$REPO/actions/runs/$id/jobs?per_page=100" \
        --jq '.jobs[] | select(.conclusion != "success" and .conclusion != "skipped") | "  \(.name): \(.conclusion)"' >&2 || true
      exit 1
    fi
    echo "wait-for-gates: run $id is $status (${elapsed}s)"
  fi
  if [ "$elapsed" -ge "$MAX" ]; then
    echo "wait-for-gates: the gates on $SHA had not finished after ${elapsed}s: refusing to publish" >&2
    exit 1
  fi
  sleep "$POLL"
done
