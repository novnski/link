#!/usr/bin/env bash
# Recover a pre-publication candidate after an installer or workflow repair.
# The operator runs the Mac tests locally. The release reviewer checks the
# receipt alongside native Intel, Linux and Windows results before approval.
set -euo pipefail

[[ "$MODE" == publish && "$GITHUB_REF" == refs/heads/main ]]
[[ "$CANDIDATE_ID" =~ ^[0-9]+$ && -n "$LOCAL_MAC_REPORT" ]]
repo="repos/$GITHUB_REPOSITORY"
artifact=$(gh api "$repo/actions/artifacts/$CANDIDATE_ID")
jq -e '.name == "release-assets" and .expired == false and
       .workflow_run.head_branch == "main" and
       .workflow_run.repository_id == .workflow_run.head_repository_id' <<< "$artifact" >/dev/null
run=$(jq -er '.workflow_run.id' <<< "$artifact")
source_sha=$(jq -er '.workflow_run.head_sha' <<< "$artifact")
gh api "$repo/actions/runs/$run" | jq -e --arg sha "$source_sha" '
  .head_sha == $sha and .event == "workflow_dispatch" and .head_branch == "main"
  and .path == ".github/workflows/release.yml" and .display_title == "Link publish from main"
' >/dev/null
gh api "$repo/compare/$source_sha...$GITHUB_SHA" | jq -e '
  (.status == "identical" or .status == "ahead") and
  all(.files[]; (.status == "modified" or .status == "added") and
    (.filename == ".github/workflows/ci.yml" or .filename == ".github/workflows/release.yml"
     or .filename == "tests/install_e2e.py" or .filename == "scripts/reuse-release.sh"
     or .filename == "docs/releases.md"))
' >/dev/null

mkdir -p target
zip=$(mktemp)
trap 'rm -f "$zip"' EXIT
gh api "$repo/actions/artifacts/$CANDIDATE_ID/zip" > "$zip"
digest=$(jq -er '.digest' <<< "$artifact")
[[ "sha256:$(shasum -a 256 "$zip" | cut -d ' ' -f1)" == "$digest" ]]
mkdir target/release-assets
unzip -q "$zip" -d target/release-assets
cd target/release-assets
shasum -a 256 -c SHA256SUMS
test -f "novnski-link-${TAG#v}.tgz"
manifest=$(shasum -a 256 SHA256SUMS | cut -d ' ' -f1)
jq -e --arg version "${TAG#v}" --arg manifest "$manifest" '
  select(.platform == "darwin" and .arch == "arm64" and .version == $version and
         .manifestSha256 == $manifest and (.passed | type == "array") and ([
           "SHA256 Link-aarch64-apple-darwin.zip", "desktop signature and resources",
           "desktop Link architecture", "desktop mlink architecture", "desktop uses released CLI",
           "desktop helper native gateway", "Homebrew native gateway", "shell native gateway",
           "shell rejects modified archive", "npm native gateway", "npx"] - .passed == []))
  | {platform, arch, version, manifestSha256, passed}
' <<< "$LOCAL_MAC_REPORT" > ../install-e2e.json
echo "Local Apple Silicon install · candidate $CANDIDATE_ID · $source_sha · $manifest" >> "$GITHUB_STEP_SUMMARY"
