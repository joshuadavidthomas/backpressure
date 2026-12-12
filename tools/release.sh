#!/usr/bin/env bash
# tools/release.sh COMMAND TAG [ARGS]: the steps of a release that release.yml runs.
#
#   check TAG              TAG names a release (vX.Y.Z or vX.Y.Z-rcN) and is an annotated tag
#                          on GITHUB_SHA, a commit on main; Cargo.toml and Cargo.lock carry its
#                          version; CHANGELOG.md is ready for it; it has no published release.
#   notes TAG              Print TAG's release notes from CHANGELOG.md: the `## [X.Y.Z]` section
#                          for a stable tag, the `## [Unreleased]` section for an rc.
#   draft TAG FILE...      Create TAG's draft release (a pre-release for an rc) with its notes
#                          and FILEs as assets, replacing a draft a failed run left behind.
#   verify-assets TAG DIR  Each asset of TAG's draft has a local copy in DIR with the sha256
#                          GitHub reports for it.
#   download TAG ASSET DIR Download one asset of TAG's draft into DIR.
#   publish TAG            Publish the draft: its notes plus the jobs this run passed.
#
# Needs GH_REPO and GH_TOKEN for everything but `notes`; check also GITHUB_SHA, publish also
# GITHUB_RUN_ID and GITHUB_SERVER_URL. Run from the repository root.
set -euo pipefail

usage() {
	echo "usage: tools/release.sh check|notes|draft|verify-assets|download|publish TAG [ARGS]" >&2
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
	local url=https://github.com/joshuadavidthomas/backpressure
	for link in "[unreleased]: $url/compare/$tag...HEAD" "[$version]: $url/releases/tag/$tag"; do
		grep -Fxq -- "$link" CHANGELOG.md || die "CHANGELOG.md is missing the link definition \`$link\`"
	done
}

check_versions() {
	local cargo lock
	cargo=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
	[[ $cargo == "$version" ]] || die "Cargo.toml's version is $cargo, not $version"
	lock=$(awk '$0 == "name = \"backpressure\"" { getline; gsub(/^version = "|"$/, ""); print; exit }' Cargo.lock)
	[[ $lock == "$version" ]] || die "Cargo.lock has backpressure ${lock:-missing}, not $version; run cargo update -p backpressure"
}

# TAG's release, draft or not, as JSON; empty when there is none.
release_json() {
	gh api --paginate "repos/$GH_REPO/releases?per_page=100" \
		--jq ".[] | select(.tag_name == \"$tag\")"
}

draft_json() {
	local json
	json=$(release_json)
	[[ -n $json ]] || die "has no release"
	[[ $(jq -r .draft <<<"$json") == true ]] || die "its release is already published"
	echo "$json"
}

case $cmd in
check)
	[[ $tag =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-rc(0|[1-9][0-9]*))?$ ]] ||
		die "is not a release's name (vX.Y.Z or vX.Y.Z-rcN)"
	ref=$(gh api "repos/$GH_REPO/git/ref/tags/$tag" --jq '.object.type + " " + .object.sha')
	[[ $ref == "tag "* ]] || die "is not an annotated tag; recreate it with \`git tag -a $tag -m $tag\`"
	commit=$(gh api "repos/$GH_REPO/git/tags/${ref#tag }" --jq 'select(.object.type == "commit") | .object.sha')
	[[ $commit == "$GITHUB_SHA" ]] || die "points at ${commit:-something not a commit}, not $GITHUB_SHA"
	# behind or identical: the commit is main's, or one of its ancestors.
	status=$(gh api "repos/$GH_REPO/compare/main...$commit" --jq .status)
	[[ $status == behind || $status == identical ]] || die "$commit is not on main (main...$commit: $status)"
	check_versions
	check_changelog
	if [[ $(release_json | jq -r .draft) == false ]]; then
		die "already has a published release"
	fi
	echo "$tag: annotated, on $commit on main, versions and CHANGELOG.md ready, not yet released"
	;;
notes)
	if is_rc; then section Unreleased; else section "$version"; fi
	;;
draft)
	[[ $# -gt 0 ]] || usage
	stale=$(release_json | jq -r 'select(.draft) | .id')
	if [[ -n $stale ]]; then
		echo "$tag: deleting the draft a failed run left behind"
		gh api -X DELETE "repos/$GH_REPO/releases/$stale"
	fi
	notes=$(mktemp)
	"$0" notes "$tag" >"$notes"
	pre=()
	if is_rc; then pre=(--prerelease); fi
	gh release create "$tag" --draft --verify-tag --title "$tag" --notes-file "$notes" "${pre[@]}" "$@"
	;;
verify-assets)
	[[ $# -eq 1 ]] || usage
	dir=$1
	assets=$(draft_json | jq -r '.assets[] | "\(.name) \(.digest)"')
	[[ -n $assets ]] || die "its draft has no assets"
	while read -r name digest; do
		[[ $digest =~ ^sha256:[0-9a-f]{64}$ ]] || die "GitHub reports no sha256 digest for $name ($digest)"
		[[ -f $dir/$name ]] || die "no local copy of $name in $dir"
		local_sum=$(sha256sum "$dir/$name" | cut -d' ' -f1)
		[[ sha256:$local_sum == "$digest" ]] || die "$name is $local_sum here, but GitHub reports $digest"
		echo "$name: $digest"
	done <<<"$assets"
	;;
download)
	[[ $# -eq 2 ]] || usage
	name=$1 dir=$2
	id=$(draft_json | jq -r --arg name "$name" '.assets[] | select(.name == $name) | .id')
	[[ -n $id ]] || die "its draft has no asset $name"
	mkdir -p "$dir"
	gh api -H 'Accept: application/octet-stream' "repos/$GH_REPO/releases/assets/$id" >"$dir/$name"
	;;
publish)
	id=$(draft_json | jq -r .id)
	run=$GITHUB_SERVER_URL/$GH_REPO/actions/runs/$GITHUB_RUN_ID
	notes=$(mktemp)
	{
		"$0" notes "$tag"
		printf '\n## Release checks\n\n[%s](%s) passed:\n\n| Job | Time |\n| --- | --- |\n' "$GITHUB_RUN_ID" "$run"
		# shellcheck disable=SC2016 # a jq program, not shell
		gh api --paginate "repos/$GH_REPO/actions/runs/$GITHUB_RUN_ID/jobs?per_page=100" --jq '
			.jobs[] | select(.conclusion == "success")
			| ((.completed_at | fromdateiso8601) - (.started_at | fromdateiso8601)) as $s
			| "| [\(.name)](\(.html_url)) | \($s / 60 | floor) min \($s % 60) s |"' | sort
	} >"$notes"
	latest=true
	if is_rc; then latest=false; fi
	gh api -X PATCH "repos/$GH_REPO/releases/$id" -F draft=false -F "body=@$notes" \
		-f make_latest="$latest" --jq .html_url
	;;
*)
	usage
	;;
esac
