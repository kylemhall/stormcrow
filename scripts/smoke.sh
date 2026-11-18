#!/bin/sh
# Exercises a running Stormcrow through its public address, the way a
# browser and a Siri Shortcut would: sign-in through the mock OIDC provider,
# sending a task between two people, the Sent view, and capture.
#
# usage: scripts/smoke.sh [base url]   (default http://localhost:8080)
# Needs curl and python3, and an instance whose OIDC provider is
# mock-oauth2-server with interactiveLogin, as in compose.yaml.

set -eu
base=${1:-http://localhost:8080}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0

pass() { printf '  ok    %s\n' "$1"; }
fail() { printf '  FAIL  %s\n' "$1"; failures=$((failures + 1)); }
check() { if [ "$2" = "$3" ]; then pass "$1"; else fail "$1: expected '$3', got '$2'"; fi; }
json() { python3 -c "import sys,json; d=json.load(sys.stdin); print($1)"; }

# Signs a test user in and leaves the session in a cookie jar; prints where
# the browser would end up
sign_in() {
    jar=$work/$1.jar
    authorize=$(curl -s -o /dev/null -w '%{redirect_url}' -c "$jar" -b "$jar" "$base/auth/login")
    callback=$(curl -s -o /dev/null -w '%{redirect_url}' \
        --data-urlencode "username=$1" --data-urlencode "claims=$2" "$authorize")
    curl -s -o /dev/null -w '%{redirect_url}' -c "$jar" -b "$jar" "$callback"
}
api() {
    user=$1 method=$2 path=$3
    shift 3
    curl -s -b "$work/$user.jar" -H 'x-stormcrow: 1' -H 'content-type: application/json' -X "$method" "$@" "$base/api/v1$path"
}

echo "Stormcrow smoke test against $base"

check "live" "$(curl -s -o /dev/null -w '%{http_code}' "$base/livez")" 200
check "ready" "$(curl -s -o /dev/null -w '%{http_code}' "$base/readyz")" 200
check "app shell" "$(curl -s "$base/" | grep -c '<title>Stormcrow</title>')" 1
check "service worker" "$(curl -s -o /dev/null -w '%{http_code}' "$base/sw.js")" 200
check "API needs a session" "$(curl -s -o /dev/null -w '%{http_code}' "$base/api/v1/tasks")" 401

# Claims go through variables: some shells brace-expand a literal {a, b}
# inside $(...), even within quotes
kyle_claims='{"email": "smoke-kyle@bywatersolutions.com", "name": "Smoke Kyle", "email_verified": true, "hd": "bywatersolutions.com"}'
liz_claims='{"email": "smoke-liz@bywatersolutions.com", "name": "Smoke Liz", "email_verified": true, "hd": "bywatersolutions.com"}'
outsider_claims='{"email": "someone@gmail.com", "email_verified": true, "name": "Outsider"}'
check "staff sign-in" "$(sign_in smoke-kyle "$kyle_claims")" "$base/"
check "second staff sign-in" "$(sign_in smoke-liz "$liz_claims")" "$base/"
check "outsider refused" "$(sign_in smoke-out "$outsider_claims")" "$base/?signin_error=not_allowed"
check "outsider has no session" "$(curl -s -o /dev/null -w '%{http_code}' -b "$work/smoke-out.jar" "$base/api/v1/me")" 401

liz_id=$(api smoke-liz GET /me | json "d['id']")
title="Smoke test $(date +%s)"
sent=$(api smoke-kyle POST /submissions -d "{\"recipient_id\": \"$liz_id\", \"title\": \"$title\", \"priority\": \"today\"}")
check "send to someone" "$(echo "$sent" | json "d['status']")" inbox

task=$(api smoke-liz GET "/tasks?status=inbox" | json "[t for t in d if t['title'] == '$title'][0]")
task_id=$(echo "$task" | python3 -c "import sys,ast; print(ast.literal_eval(sys.stdin.read())['id'])")
check "it lands in their Inbox, marked as from the sender" \
    "$(api smoke-liz GET "/tasks/$task_id" | json "d['submitted_by']['name']")" "Smoke Kyle"
api smoke-liz PATCH "/tasks/$task_id" -H 'if-match: 1' -d '{"title": "renamed privately", "priority": "soon"}' >/dev/null
api smoke-liz POST "/tasks/$task_id/move" -d '{"status": "focus"}' >/dev/null
item=$(api smoke-kyle GET /submissions/sent | json "[i for i in d if i['title'] == '$title'][0]")
check "Sent shows where it is now" "$(echo "$item" | python3 -c "import sys,ast; print(ast.literal_eval(sys.stdin.read())['status'])")" focus
check "Sent keeps the sender's own priority" "$(echo "$item" | python3 -c "import sys,ast; print(ast.literal_eval(sys.stdin.read())['priority'])")" today
check "Sent never shows the recipient's edits" "$(api smoke-kyle GET /submissions/sent | grep -c 'renamed privately' || true)" 0
check "the sender can't open the task" "$(curl -s -o /dev/null -w '%{http_code}' -b "$work/smoke-kyle.jar" "$base/api/v1/tasks/$task_id")" 404

token=$(api smoke-kyle POST /tokens -d '{"name": "smoke test"}' | json "d['token']")
reply=$(curl -s -H "Authorization: Bearer $token" -H 'content-type: application/json' \
    -d '{"text": "Captured by the smoke test", "priority": "now"}' "$base/api/v1/capture")
check "capture" "$reply" "Added to your Inbox as Now."
check "a capture token reaches nothing else" \
    "$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $token" "$base/api/v1/tasks")" 401

if [ "$failures" -gt 0 ]; then
    echo "$failures check(s) failed"
    exit 1
fi
echo "all checks passed"
