#!/usr/bin/env bash
# tools/selfupdate.sh COMMAND FROM [ARGS]: the steps selfupdate.yml runs to check that an older
# stable release's `bp self update` installs GitHub's latest release.
#
#   latest FROM             FROM is a stable tag (vX.Y.Z) and not the latest release. Print the
#                           latest release's tag, and write it as `tag` to GITHUB_OUTPUT when set.
#   install FROM ASSET DIR  Download FROM's release asset ASSET (bp_<os>_<arch>.tar.gz or .zip),
#                           verify its attestation, and extract it into DIR.
#   check FROM TO BP        With BP, the executable from FROM's archive: install the rust and
#                           python packs, then check that `bp self check` exits 1, `bp self update`
#                           installs TO, `bp self check` then exits 0, and the packs still work
#                           (`bp report src`). Failures are GitHub Actions error annotations.
#
# Needs GH_REPO and GH_TOKEN for latest and install. check uses the BP_LANGS_DIR and BP_CACHE_DIR
# it is given, and passes GITHUB_TOKEN on to bp. Run from the repository root.
set -euo pipefail

usage() {
	echo "usage: tools/selfupdate.sh latest FROM | install FROM ASSET DIR | check FROM TO BP" >&2
	exit 2
}

[[ $# -ge 2 ]] || usage
cmd=$1 from=$2
shift 2

die() {
	echo "$from: $*" >&2
	exit 1
}

# A path the tools here accept: on Windows (Git Bash), runner paths come as `D:\a\_temp`.
unix_path() {
	if command -v cygpath >/dev/null; then cygpath -u "$1"; else printf '%s\n' "$1"; fi
}

[[ $from =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || die "is not a stable release tag (vX.Y.Z)"

case $cmd in
latest)
	[[ $# -eq 0 ]] || usage
	latest=$(gh release view --json tagName --jq .tagName)
	[[ $latest != "$from" ]] || die "is already the latest release; there is nothing to update to"
	echo "Updating from $from to $latest" >&2
	echo "$latest"
	if [[ -n ${GITHUB_OUTPUT:-} ]]; then echo "tag=$latest" >>"$GITHUB_OUTPUT"; fi
	;;
install)
	[[ $# -eq 2 ]] || usage
	asset=$1 dir=$(unix_path "$2")
	download=$(mktemp -d)
	gh release download "$from" --pattern "$asset" --dir "$download"
	gh attestation verify "$download/$asset" --repo "$GH_REPO"
	mkdir -p "$dir"
	case $asset in
	*.tar.gz) tar -xzf "$download/$asset" -C "$dir" ;;
	# Git Bash's tar can't read zip archives; PowerShell can, on every Windows runner.
	*.zip)
		SRC=$(cygpath -w "$download/$asset") DEST=$(cygpath -w "$dir") \
			pwsh -NoProfile -Command 'Expand-Archive -LiteralPath $env:SRC -DestinationPath $env:DEST'
		;;
	*) die "doesn't know how to extract $asset" ;;
	esac
	;;
check)
	[[ $# -eq 2 ]] || usage
	to=$1 bp=$(unix_path "$2")
	# Each check below reads an exit status, so a failing command must not end the script.
	set +e

	fail() {
		echo "::error title=bp self update $from -> $to::$*"
		exit 1
	}
	expect_version() {
		local actual
		actual=$("$bp" --version) || fail "\`bp --version\` failed"
		[[ $actual == "bp ${1#v}" ]] || fail "expected \`bp ${1#v}\`, got \`$actual\`"
	}

	expect_version "$from"

	echo "::group::bp lang add rust python (at $from)"
	"$bp" lang add rust python || fail "\`bp lang add\` failed on $from"
	echo "::endgroup::"

	echo "::group::bp self check (expect 1: update available)"
	"$bp" self check
	code=$?
	echo "::endgroup::"
	[[ $code == 1 ]] || fail "\`bp self check\` on $from exited $code, expected 1 (update available)"

	echo "::group::bp self update"
	out=$("$bp" self update)
	code=$?
	printf '%s\n' "$out"
	echo "::endgroup::"
	[[ $code == 0 ]] || fail "\`bp self update\` exited $code"
	want="Updated bp ${from#v} -> ${to#v} at "
	grep -qF "$want" <<<"$out" || fail "\`bp self update\` didn't print \`$want<path>\`"

	expect_version "$to"

	echo "::group::bp self check (expect 0: up to date)"
	"$bp" self check
	code=$?
	echo "::endgroup::"
	[[ $code == 0 ]] || fail "\`bp self check\` on $to exited $code, expected 0 (up to date)"

	# Installed packs don't record the ref they were fetched at, so this checks only that they
	# survive the update and work with the new bp, not that changed packs came from $to (#93).
	echo "::group::bp lang list and bp report src (at $to)"
	list=$("$bp" lang list) || fail "\`bp lang list\` failed on $to"
	printf '%s\n' "$list"
	for pack in rust python; do
		grep -qw "$pack" <<<"$list" || fail "the $pack pack is missing after the update"
	done
	"$bp" report src >/dev/null || fail "\`bp report src\` failed on $to with the updated packs"
	echo "::endgroup::"

	echo "bp $from -> $to: updated, packs checked, self check up to date"
	;;
*) usage ;;
esac
