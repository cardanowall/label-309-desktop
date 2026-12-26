#!/usr/bin/env bash
# The settings of the repository on GitHub that a release relies on. RELEASING.md says what each
# of them is for. An administrator runs it once, after the first commit is there, and can run it
# again: what is set already stays or is set anew.
#
#   scripts/repository-settings.sh <the GitHub name of who allows a release>
set -euo pipefail
export GH_HOST=github.com

repo=repos/cardanowall/label-309-desktop
person=$(gh api "users/${1:?the GitHub name of who allows a release}" --jq .id)

# An environment that this person has to let a job into, each time, and that only these branches
# and tags get to. An administrator could let it in without them otherwise.
environment() {
  local at="$repo/environments/$1" there from
  gh api --silent --method PUT "$at" --input - << JSON
{
  "can_admins_bypass": false,
  "prevent_self_review": false,
  "reviewers": [{ "type": "User", "id": $person }],
  "deployment_branch_policy": { "protected_branches": false, "custom_branch_policies": true }
}
JSON
  if [[ $(gh api "$at" --jq .can_admins_bypass) != false ]]; then
    echo "Administrators can still bypass the rules of $1. Turn that off by hand, in" \
      "Settings → Environments → $1, and start this again." >&2
    exit 1
  fi
  there=$(gh api "$at/deployment-branch-policies" --jq '.branch_policies[] | .type + " " + .name')
  for from in "${@:2}"; do
    if ! grep --quiet --line-regexp --fixed-strings -- "$from" <<< "$there"; then
      gh api --silent --method POST "$at/deployment-branch-policies" \
        --raw-field "type=${from%% *}" --raw-field "name=${from#* }"
    fi
  done
}

# A set of rules with this name, which comes from the input.
rules() {
  local id
  id=$(gh api "$repo/rulesets?includes_parents=false" --jq ".[] | select(.name == \"$1\") | .id")
  if [[ -n "$id" ]]; then
    gh api --silent --method PUT "$repo/rulesets/$id" --input -
  else
    gh api --silent --method POST "$repo/rulesets" --input -
  fi
}

rules 'Only a release makes a version' << JSON
{
  "name": "Only a release makes a version",
  "target": "tag",
  "enforcement": "active",
  "bypass_actors": [{ "actor_type": "User", "actor_id": $person, "bypass_mode": "always" }],
  "conditions": { "ref_name": { "include": ["refs/tags/v*"], "exclude": [] } },
  "rules": [{ "type": "creation" }]
}
JSON
rules 'A version stays what it is' << 'JSON'
{
  "name": "A version stays what it is",
  "target": "tag",
  "enforcement": "active",
  "conditions": { "ref_name": { "include": ["refs/tags/v*"], "exclude": [] } },
  "rules": [
    { "type": "update", "parameters": { "update_allows_fetch_and_merge": false } },
    { "type": "deletion" },
    { "type": "non_fast_forward" }
  ]
}
JSON
rules 'The channels keep their history' << 'JSON'
{
  "name": "The channels keep their history",
  "target": "branch",
  "enforcement": "active",
  "conditions": { "ref_name": { "include": ["refs/heads/channels"], "exclude": [] } },
  "rules": [{ "type": "deletion" }, { "type": "non_fast_forward" }]
}
JSON

gh api --silent --method PUT "$repo/immutable-releases"
gh api --silent --method PUT "$repo/private-vulnerability-reporting"

# The page that the installed apps ask, made by the workflow `channel`. GitHub makes its
# environment with it, so that one comes after.
if gh api --silent "$repo/pages" 2> /dev/null; then method=PUT; else method=POST; fi
gh api --silent --method "$method" "$repo/pages" --raw-field build_type=workflow

environment update-signing-stable 'tag v*'
environment update-signing-beta 'tag v*'
environment github-pages 'tag v*' 'branch main'

echo 'All is set.'
