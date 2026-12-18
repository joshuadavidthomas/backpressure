#!/usr/bin/env bash
# tools/release.sh COMMAND TAG [ARGS]: the steps of a release that release.yml runs.
#
#   check TAG              TAG names a release (vX.Y.Z or vX.Y.Z-rcN), GITHUB_SHA is on main,
#                          and CHANGELOG.md has its notes.
#   notes TAG              Print TAG's release notes from CHANGELOG.md: the `## [X.Y.Z]` section
#                          for a stable tag, the `## [Unreleased]` section for an rc.
#   draft TAG FILE...      Create TAG's draft release (a pre-release for an rc) with its notes
#                          and FILEs as assets.
#   publish TAG            Publish the draft as it is, its notes unchanged.
#   milestones TAG         After a stable TAG vX.Y.Z is published: open milestones vX.Y.(Z+1)
#                          and vX.(Y+1).0 if missing, then close every open vA.B.C milestone at
#                          or below X.Y.Z, moving its open issues and PRs to vX.Y.(Z+1). An rc
#                          changes nothing.
#
# Needs GH_REPO and GH_TOKEN for everything but `notes`; check also GITHUB_SHA. Run from the
# repository root.
set -euo pipefail

usage() {
	echo "usage: tools/release.sh check|notes|draft|publish|milestones TAG [ARGS]" >&2
	exit 2
}

[[ $# -ge 2 ]] || usage
cmd=$1 tag=$2
shift 2
version=${tag#v}

die() {
	echo "$tag: $*" >&2
	exit 1
}

is_rc() { [[ $tag == *-rc* ]]; }

# The body of CHANGELOG.md's `## [NAME]` section (an optional ` - YYYY-MM-DD` may follow the
# heading), without the blank lines around it. Stops at the next `## ` heading or at the link
# definitions that close the file.
section() {
	awk -v name="$1" '
		BEGIN { heading = "## [" name "]" }
		found && (/^## / || /^\[[^]]+\]: /) { exit }
		found { lines[++n] = $0 }
		!found && (index($0, heading) == 1) {
			rest = substr($0, length(heading) + 1)
			if (rest == "" || rest ~ /^ - [0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]$/) found = 1
		}
		END {
			if (!found) exit 1
			first = 1; last = n
			while (first <= last && lines[first] ~ /^[[:space:]]*$/) first++
			while (last >= first && lines[last] ~ /^[[:space:]]*$/) last--
			for (i = first; i <= last; i++) print lines[i]
		}
	' CHANGELOG.md
}

check_changelog() {
	local unreleased
	unreleased=$(section Unreleased) || die "CHANGELOG.md has no \`## [Unreleased]\` section"
	if is_rc; then
		[[ -n $unreleased ]] || die "CHANGELOG.md's [Unreleased] section is empty; it is the rc's release notes"
		return
	fi
	[[ -z $unreleased ]] || die "CHANGELOG.md's [Unreleased] section still has entries; move them under \`## [$version]\`"
	local notes
	notes=$(section "$version") || die "CHANGELOG.md has no \`## [$version]\` section"
	[[ -n $notes ]] || die "CHANGELOG.md's [$version] section is empty"
}

# The ID of TAG's draft release.
draft_id() {
	gh api --paginate "repos/$GH_REPO/releases?per_page=100" \
		--jq ".[] | select(.tag_name == \"$tag\" and .draft) | .id"
}

# The number of the open milestone titled $1, created when there is none.
ensure_milestone() {
	local title=$1 number
	number=$(gh api --paginate "repos/$GH_REPO/milestones?state=open&per_page=100" \
		--jq ".[] | select(.title == \"$title\") | .number")
	if [[ -z $number ]]; then
		echo "$tag: creating milestone $title" >&2
		number=$(gh api -X POST "repos/$GH_REPO/milestones" -f title="$title" --jq .number)
	fi
	echo "$number"
}

# Whether version $1 (A.B.C) is at or below version $2.
version_at_most() {
	local a b
	IFS=. read -r -a a <<<"$1"
	IFS=. read -r -a b <<<"$2"
	for i in 0 1 2; do
		((a[i] < b[i])) && return 0
		((a[i] > b[i])) && return 1
	done
	return 0
}

case $cmd in
check)
	[[ $tag =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-rc(0|[1-9][0-9]*))?$ ]] ||
		die "is not a release's name (vX.Y.Z or vX.Y.Z-rcN)"
	# behind or identical: the commit is main's, or one of its ancestors.
	status=$(gh api "repos/$GH_REPO/compare/main...$GITHUB_SHA" --jq .status)
	[[ $status == behind || $status == identical ]] || die "$GITHUB_SHA is not on main (main...$GITHUB_SHA: $status)"
	check_changelog
	echo "$tag: on main, CHANGELOG.md ready"
	;;
notes)
	if is_rc; then section Unreleased; else section "$version"; fi
	;;
draft)
	[[ $# -gt 0 ]] || usage
	notes=$(mktemp)
	"$0" notes "$tag" >"$notes"
	pre=()
	if is_rc; then pre=(--prerelease); fi
	gh release create "$tag" --draft --verify-tag --title "$tag" --notes-file "$notes" "${pre[@]}" "$@"
	;;
publish)
	id=$(draft_id)
	[[ -n $id ]] || die "has no draft release"
	latest=true
	if is_rc; then latest=false; fi
	gh api -X PATCH "repos/$GH_REPO/releases/$id" -F draft=false -f make_latest="$latest" --jq .html_url
	;;
milestones)
	if is_rc; then
		echo "$tag: a pre-release; milestones unchanged"
		exit 0
	fi
	[[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || die "is not a stable release (vX.Y.Z)"
	major=${BASH_REMATCH[1]} minor=${BASH_REMATCH[2]} patch=${BASH_REMATCH[3]}
	next_patch=v$major.$minor.$((patch + 1))
	target=$(ensure_milestone "$next_patch")
	ensure_milestone "v$major.$((minor + 1)).0" >/dev/null
	gh api --paginate "repos/$GH_REPO/milestones?state=open&per_page=100" --jq '.[] | "\(.number) \(.title)"' |
		while read -r number title; do
			[[ $title =~ ^v([0-9]+\.[0-9]+\.[0-9]+)$ ]] || continue
			version_at_most "${BASH_REMATCH[1]}" "$version" || continue
			# The issues API lists pull requests too.
			for item in $(gh api --paginate "repos/$GH_REPO/issues?milestone=$number&state=open&per_page=100" --jq '.[].number'); do
				echo "$tag: moving #$item from $title to $next_patch"
				gh api -X PATCH "repos/$GH_REPO/issues/$item" -F milestone="$target" --silent
			done
			echo "$tag: closing milestone $title"
			gh api -X PATCH "repos/$GH_REPO/milestones/$number" -f state=closed --silent
		done
	;;
*)
	usage
	;;
esac
