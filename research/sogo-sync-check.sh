#!/usr/bin/env bash
# Copyright 2026 hrzlgnm
# SPDX-License-Identifier: MIT
#
# Times the requests behind the slow check in research/sogo-sync-check.md.
# Only reads from the server, and prints no Calendar content.
set -euo pipefail

if (($# < 2 || $# > 3)); then
  echo "usage: $0 <server> <user> [calendar]" >&2
  echo "  e.g. $0 sogo.example.org jane   (calendar defaults to 'personal')" >&2
  exit 2
fi

server=${1%/}
[[ $server == *://* ]] || server=https://$server
if [[ $server != https://* ]]; then
  echo "Only https:// servers: anything else would send the password in the clear." >&2
  exit 2
fi
user=$2
url="$server/SOGo/dav/$user/Calendar/${3:-personal}/"

IFS= read -rsp "Password for $user: " password
echo

# curl reads the login from a pipe, so the password never shows in `ps`.
login=$user:$password
login=${login//\\/\\\\}
login=${login//\"/\\\"}

answer=$(mktemp)
trap 'rm -f "$answer"' EXIT

# Whether the answer holds the property in a propstat that succeeded.
answered() { # property
  tr -d '\r\n' <"$answer" | awk -v name="$1" '
    BEGIN { status = "<([A-Za-z0-9_.-]+:)?status[^>]*>[ \t]*HTTP/[0-9.]+ 200" }
    {
      count = split($0, propstats, /<\/([A-Za-z0-9_.-]+:)?propstat>/)
      for (i = 1; i <= count; i++)
        if (propstats[i] ~ ("[<:]" name "[ />]") && propstats[i] ~ status) found = 1
    }
    END { exit !found }'
}

ask() { # label, method, body, property a PROPFIND must have answered
  local result
  result=$(curl -sS -K <(printf 'user = "%s"\n' "$login") -o "$answer" \
    -X "$2" -H 'Depth: 0' -H 'Content-Type: application/xml; charset=utf-8' \
    --data "$3" -w '%{http_code} %{time_total}' "$url")
  printf '%-28s HTTP %s  %ss\n' "$1" "${result% *}" "${result#* }"
  if [[ $result != 207* ]]; then
    echo "Expected HTTP 207; stopping. Check the server, user, calendar and password." >&2
    exit 1
  fi
  if [[ -n ${4:-} ]] && ! answered "$4"; then
    echo "  not usable: the server did not answer $4"
  fi
}

report() { # label, sync-token element
  ask "$1" REPORT '<d:sync-collection xmlns:d="DAV:">'"$2"'<d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop></d:sync-collection>'
}

for round in 1 2; do
  echo "Round $round"
  ask 'privileges only' PROPFIND '<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-privilege-set/></d:prop></d:propfind>' current-user-privilege-set
  ask 'getctag only' PROPFIND '<d:propfind xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/"><d:prop><cs:getctag/></d:prop></d:propfind>' getctag
  # On SOGo the ctag and the sync token are the same number.
  token=$(sed -nE 's/.*getctag[^>]*>"?([0-9]+)"?<.*/\1/p' "$answer" | head -n 1)
  if [[ -n $token ]]; then
    report 'sync-collection, token' "<d:sync-token>$token</d:sync-token>"
  else
    echo 'sync-collection, token       skipped: no numeric getctag in the answer'
  fi
  report 'sync-collection, no token' '<d:sync-token/>'
done
