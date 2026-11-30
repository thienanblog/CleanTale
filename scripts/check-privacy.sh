#!/usr/bin/env bash
# Blocks personal data and secrets from entering the repository (see "Privacy rules" in AGENTS.md).
#
#   scripts/check-privacy.sh          check staged changes (used by .githooks/pre-commit)
#   scripts/check-privacy.sh --all    check every tracked file
#   scripts/check-privacy.sh --message FILE   check a commit message (used by .githooks/commit-msg)
#
# Exit code 1 lists each problem as file:line. Fix the content; do not bypass the hook.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

mode="${1:-staged}"
fail=0

# Paths whose content is never scanned (generated or this script itself).
skip_re='^(pnpm-lock\.yaml|Cargo\.lock|scripts/check-privacy\.sh)$'

# Text patterns (extended regex). Placeholders such as /Users/<name> do not match.
patterns=(
  'home path|/Users/[A-Za-z0-9._-]+'
  'home path|/home/[a-z][a-z0-9._-]*'
  'home path|[A-Za-z]:\\\\?Users\\\\?[A-Za-z0-9._-]+'
  'email address|[A-Za-z0-9._%+-]+@[A-Za-z][A-Za-z0-9-]*(\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}'
  'private key|-----BEGIN [A-Z ]*PRIVATE KEY-----'
  'GitHub token|(ghp|gho|ghu|ghs)_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}'
  'API key|sk-[A-Za-z0-9_-]{20,}|AKIA[0-9A-Z]{16}|xox[abprs]-[A-Za-z0-9-]{10,}'
)
# Allowed matches for the email pattern.
email_ok_re='@(users\.noreply\.github\.com|example\.(com|org|net)|anthropic\.com)$'

# Files that must never be added, whatever their content.
blocked_file_re='(^|/)(\.env(\..*)?|history\.jsonl)$|\.(p12|p8|pem|cer|mobileprovision|provisionprofile|keychain)$'
# Media allowed only in these folders.
media_re='\.(png|jpe?g|gif|webp|heic|bmp|tiff?|mov|mp4|m4v)$'
media_ok_re='^(src-tauri/icons/|public/|docs/assets/)'

report() {
  printf '  %s: %s\n' "$1" "$2" >&2
  fail=1
}

if [[ "$mode" == "--all" ]]; then
  files=$(git ls-files)
elif [[ "$mode" == "--message" ]]; then
  files=""
else
  files=$(git diff --cached --name-only --diff-filter=AM)
fi

while IFS= read -r f; do
  [[ -z "$f" ]] && continue
  if [[ "$f" =~ $blocked_file_re ]]; then
    report "$f" "file type must not be committed (secrets or personal data)"
  fi
  if [[ "$f" =~ $media_re ]] && ! [[ "$f" =~ $media_ok_re ]]; then
    report "$f" "image or video outside src-tauri/icons/, public/ or docs/assets/ (screenshots can leak personal data)"
  fi
done <<< "$files"

# Lines to scan: added lines of staged changes, or every line of tracked files.
scan_lines() {
  if [[ "$mode" == "--message" ]]; then
    awk '!/^#/ { print "COMMIT_MSG:" NR ":" $0 }' "${2:?commit message file}"
  elif [[ "$mode" == "--all" ]]; then
    git grep -I -n -E '.' -- . | grep -Ev "^($(echo "$skip_re" | sed 's/^\^(//; s/)\$$//')):" || true
  else
    git diff --cached -U0 --diff-filter=AM --no-color | awk '
      /^\+\+\+ b\// { file = substr($0, 7); next }
      /^@@/ { split($3, a, ","); line = substr(a[1], 2) + 0; next }
      /^\+/ { print file ":" line ":" substr($0, 2); line++ }
    ' | grep -Ev "^($(echo "$skip_re" | sed 's/^\^(//; s/)\$$//')):" || true
  fi
}

lines=$(scan_lines "$@")
for entry in "${patterns[@]}"; do
  label="${entry%%|*}"
  regex="${entry#*|}"
  while IFS= read -r hit; do
    [[ -z "$hit" ]] && continue
    location="${hit%%:*}:$(echo "$hit" | cut -d: -f2)"
    text="$(echo "$hit" | cut -d: -f3-)"
    if [[ "$label" == "email address" ]]; then
      bad=0
      while IFS= read -r m; do
        [[ "$m" =~ $email_ok_re ]] || bad=1
      done < <(echo "$text" | grep -oE "$regex")
      [[ $bad -eq 0 ]] && continue
    fi
    report "$location" "$label"
  done < <(echo "$lines" | grep -E -- "^[^:]+:[0-9]+:.*($regex)" || true)
done

if [[ $fail -ne 0 ]]; then
  echo "check-privacy: personal data or secrets found (see AGENTS.md, Privacy rules)." >&2
  exit 1
fi
echo "check-privacy: ok"
