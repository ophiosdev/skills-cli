#!/usr/bin/env bash
# Watch a GitHub Actions run and retry cancelled Apple jobs with no reported
# steps. Apple targets are identified by "apple-darwin" in their job names.
#
# Requires gh and jq, plus gh authentication with permission to rerun workflows.
# Usage from the repository root: bash .github/retry-apple.sh [RUN_ID]
# Examples:
#   bash .github/retry-apple.sh
#   MAX_RETRIES=5 RETRY_DELAY=120 bash .github/retry-apple.sh 123456789
#
# Exit 0 on full workflow success; exit nonzero for errors, non-retryable
# results, or an exhausted retry budget. gh/API failures also stop the script.
# Reruns change remote workflow state; stopping this watcher does not cancel
# the GitHub Actions run.
set -euo pipefail

# Environment overrides fall back to these defaults when unset or empty.
REPO="${REPO:-ophiosdev/skills-cli}" # GitHub OWNER/REPO to watch and rerun.
WORKFLOW="${WORKFLOW:-release.yml}" # Workflow name/file for run discovery only.
RUN_ID="${1:-}" # Optional run ID supplied as the first positional argument.
POLL_INTERVAL="${POLL_INTERVAL:-30}" # Seconds between polls of an unfinished run.
RETRY_DELAY="${RETRY_DELAY:-60}" # Seconds to wait before an eligible rerun.
MAX_RETRIES="${MAX_RETRIES:-20}" # Rerun budget for this invocation; 0 disables retries.

if ! command -v gh >/dev/null 2>&1 || ! command -v jq >/dev/null 2>&1; then
  echo "Error: requires 'gh' and 'jq' installed." >&2
  exit 1
fi

# Discover the latest workflow run once; later polls keep watching that run ID.
if [[ -z "$RUN_ID" ]]; then
  RUN_ID="$(gh run list -R "$REPO" -w "$WORKFLOW" -L 1 --json databaseId --jq '.[0].databaseId')"
  if [[ -z "$RUN_ID" || "$RUN_ID" == "null" ]]; then
    echo "Error: could not find a workflow run for $WORKFLOW in $REPO." >&2
    exit 1
  fi
fi

echo "Watching $REPO run $RUN_ID (https://github.com/$REPO/actions/runs/$RUN_ID)"

retries=0
while true; do
  # Refresh the run's current attempt and job details on every poll.
  run_json="$(gh run view "$RUN_ID" -R "$REPO" --json status,conclusion,attempt,jobs,url)"

  status="$(jq -r '.status' <<<"$run_json")"
  conclusion="$(jq -r '.conclusion // "-"' <<<"$run_json")"
  attempt="$(jq -r '.attempt' <<<"$run_json")"
  apple_summary="$(jq -r '
    [.jobs[]
     | select(.name | contains("apple-darwin"))
     | "\(.name): \(.conclusion // .status)"]
    | join(" | ")
  ' <<<"$run_json")"

  printf '[%s] attempt=%s status=%s conclusion=%s | %s\n' \
    "$(date '+%H:%M:%S')" "$attempt" "$status" "$conclusion" "$apple_summary"

  # Wait for the entire workflow to finish before making a retry decision.
  if [[ "$status" != "completed" ]]; then
    sleep "$POLL_INTERVAL"
    continue
  fi

  if [[ "$conclusion" == "success" ]]; then
    echo "Release succeeded! $(jq -r '.url' <<<"$run_json")"
    exit 0
  fi

  # Ignore successful and skipped jobs, including skipped downstream publishing.
  # Every remaining job must be an Apple target, cancelled, with no reported
  # steps. This queue-cancellation heuristic does not prove why it was cancelled.
  bad_jobs="$(jq '
    [.jobs[]
     | select(.conclusion != "success" and .conclusion != "skipped")
     | {
         name,
         conclusion,
         steps: (.steps | length),
         unpicked_apple: ((.name | contains("apple-darwin")) and .conclusion == "cancelled" and (.steps | length) == 0)
       }]
  ' <<<"$run_json")"

  # Require at least one retryable job: jq's all() is also true for an empty array.
  all_unpicked_apple="$(jq -r 'length > 0 and all(.[]; .unpicked_apple)' <<<"$bad_jobs")"

  if [[ "$all_unpicked_apple" != "true" ]]; then
    echo "Stopping: non-retryable failure or cancellation detected:" >&2
    jq . <<<"$bad_jobs" >&2
    exit 1
  fi

  if (( retries >= MAX_RETRIES )); then
    echo "Stopping: reached MAX_RETRIES=$MAX_RETRIES." >&2
    exit 1
  fi

  retries=$((retries + 1))
  echo "Apple job(s) cancelled in queue. Retrying ($retries/$MAX_RETRIES) in ${RETRY_DELAY}s..."
  sleep "$RETRY_DELAY"

  # Rerun failed jobs and their dependents rather than the entire workflow.
  gh run rerun "$RUN_ID" -R "$REPO" --failed
  # Give GitHub a short window to register the next attempt before polling.
  sleep 10
done
