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
user=$2
url="$server/SOGo/dav/$user/Calendar/${3:-personal}/"

read -rsp "Password for $user: " password
echo

# curl reads the login from a pipe, so the password never shows in `ps`.
login=$user:$password
login=${login//\\/\\\\}
login=${login//\"/\\\"}

answer=$(mktemp)
trap 'rm -f "$answer"' EXIT

ask() { # label, method, body
  local result
  result=$(curl -sS -K <(printf 'user = "%s"\n' "$login") -o "$answer" \
    -X "$2" -H 'Depth: 0' -H 'Content-Type: application/xml; charset=utf-8' \
    --data "$3" -w '%{http_code} %{time_total}' "$url")
  printf '%-28s HTTP %s  %ss\n' "$1" "${result% *}" "${result#* }"
  if [[ $result != 207* ]]; then
    echo "Expected HTTP 207; stopping. Check the server, user, calendar and password." >&2
    exit 1
  fi
}

report() { # label, sync-token element
  ask "$1" REPORT '<d:sync-collection xmlns:d="DAV:">'"$2"'<d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop></d:sync-collection>'
}

for round in 1 2; do
  echo "Round $round"
  ask 'privileges only' PROPFIND '<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-privilege-set/></d:prop></d:propfind>'
  ask 'getctag only' PROPFIND '<d:propfind xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/"><d:prop><cs:getctag/></d:prop></d:propfind>'
  # On SOGo the ctag and the sync token are the same number.
  token=$(sed -nE 's/.*getctag[^>]*>"?([0-9]+)"?<.*/\1/p' "$answer" | head -n 1)
  if [[ -n $token ]]; then
    report 'sync-collection, token' "<d:sync-token>$token</d:sync-token>"
  else
    echo 'sync-collection, token       skipped: no numeric getctag in the answer'
  fi
  report 'sync-collection, no token' '<d:sync-token/>'
done
