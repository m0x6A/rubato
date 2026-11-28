#!/usr/bin/env bash
# Start two rubato-servers, run Playwright against both, stop them.
#
# Server 1 (port 18090, project "dev"): dev mode against a seeded local git repository.
# Server 2 (port 18091, project "app"): no dev user, configured as a GitHub App with a key made
# here, against e2e/github-standin.ts (port 18092) in place of github.com and api.github.com.
# The stand-in checks the App's signature with the matching public key.
#
# The repository stands in for GitHub (RUBATO_LOCAL_REPOS): the map is read from its `main`, a
# plan with a Flows table sits on branch `issue/901-lens`, and open issues come from
# fixtures/issues.json (RUBATO_DEV_ISSUES). Real git underneath, so plans, the plan lens and map
# proposals run for real. The poll interval is short because plans and open issues arrive by poll.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$(cd .. && pwd)"
BIN="${RUBATO_SERVER_BIN:-$ROOT/target/debug/rubato-server}"
[ -x "$BIN" ] || { echo "build the server first: cargo build -p rubato-server" >&2; exit 2; }
[ -f dist/index.html ] || { echo "build the web first: pnpm build" >&2; exit 2; }
TMP="$(mktemp -d)"
PID=""
APP_PID=""
GH_PID=""
trap 'for p in $PID $APP_PID $GH_PID; do kill "$p" 2>/dev/null || true; done; rm -rf "$TMP"' EXIT

# Seed: main holds the map; issue/901-lens adds the plan.
SEED="$TMP/seed"
g() { git -C "$SEED" -c user.name=e2e -c user.email=e2e@example.invalid "$@"; }
git init -q -b main "$SEED"
mkdir -p "$SEED/docs/design" "$SEED/docs/plans"
cp "$ROOT/docs/design/rubato-map.yml" "$SEED/docs/design/rubato-map.yml"
g add -A && g commit -q -m "map"
g switch -q -c issue/901-lens
cp e2e/fixtures/901.md "$SEED/docs/plans/901.md"
g add -A && g commit -q -m "plan for #901"
# Issue #80: plans of voice-note issues nobody pinned, found by their branch (ADR 0032).
for n in 914 915; do
  g switch -q main
  g switch -q -c "issue/$n-voice"
  mkdir -p "$SEED/docs/plans"
  cp "e2e/fixtures/$n.md" "$SEED/docs/plans/$n.md"
  g add -A && g commit -q -m "plan for #$n"
done
# Issue #265: a plan on issue/930-closed, whose issue is closed on GitHub (label dev:closed in
# fixtures/issues.json): finished, so in no default list.
g switch -q main
g switch -q -c issue/930-closed
mkdir -p "$SEED/docs/plans"
cp e2e/fixtures/930.md "$SEED/docs/plans/930.md"
g add -A && g commit -q -m "plan for #930"
# Issue #122: a plan with a room, on issue/916-room.
g switch -q main
g switch -q -c issue/916-room
mkdir -p "$SEED/docs/plans"
cp e2e/fixtures/916.md "$SEED/docs/plans/916.md"
g add -A && g commit -q -m "plan for #916"
# Issue #82: a pull request (RUBATO_DEV_PULLS) from issue/917-pull into e2e/pull-base, a branch of
# its own so the merge the dev test makes never moves main, where the map is read.
g switch -q main
g switch -q -c e2e/pull-base
g switch -q -c issue/917-pull
echo "merged from Rubato" > "$SEED/PULL.md"
g add -A && g commit -q -m "a change to merge from Rubato"
# Issue #373: two pull requests with workflow runs ("runs" in fixtures/pulls.json), one failed and
# one in progress, for the Status view. Each on a branch of its own off e2e/pull-base.
for b in status-red status-running; do
  g switch -q e2e/pull-base
  g switch -q -c "e2e/$b"
  echo "$b" > "$SEED/STATUS.md"
  g add -A && g commit -q -m "a change for the Status view: $b"
done
g switch -q main
git clone -q --bare "$SEED" "$TMP/rubato.git"

# Two workspaces (issue #89): default reads the map from the seeded repository, as before;
# shop is a second, small map from a file. The app server keeps the legacy single-map variables.
cat > "$TMP/workspaces.yml" <<YAML
workspaces:
  - id: default
    map_repo: m0x6A/rubato
    map_path: docs/design/rubato-map.yml
    map_ref: main
  - id: shop
    name: Shop
    map_repo: acme/shop-map
    map_path: system-map.yml
    map_file: $PWD/e2e/fixtures/shop-map.yml
YAML
RUBATO_BIND=127.0.0.1:18090 RUBATO_PUBLIC_URL=http://127.0.0.1:18090 RUBATO_DEV_USER=m0x6A \
  RUBATO_DATABASE_URL="sqlite://$TMP/e2e.db?mode=rwc" \
  RUBATO_LOCAL_REPOS="m0x6A/rubato=$TMP/rubato.git" RUBATO_WORKSPACES_FILE="$TMP/workspaces.yml" \
  RUBATO_DEV_ISSUES="$PWD/e2e/fixtures/issues.json" \
  RUBATO_DEV_PULLS="$PWD/e2e/fixtures/pulls.json" \
  RUBATO_WEB_DIST="$PWD/dist" RUBATO_GITHUB_POLL_SECS=5 RUST_LOG=info \
  RUBATO_CONTEXT_GRAPH=1 \
  "$BIN" > "$TMP/server.log" 2>&1 &
PID=$!
for _ in $(seq 1 50); do
  curl -sf http://127.0.0.1:18090/api/health > /dev/null 2>&1 && break
  sleep 0.2
done
curl -sf http://127.0.0.1:18090/api/health > /dev/null || { echo "server did not start"; cat "$TMP/server.log"; exit 1; }
# The first poll tick loads the map and lists the open issues.
for _ in $(seq 1 50); do
  curl -sf http://127.0.0.1:18090/api/t/default/w/default/overview 2>/dev/null | grep -q '"number":902' && break
  sleep 0.2
done
curl -sf http://127.0.0.1:18090/api/t/default/w/default/overview | grep -q '"number":902' || { echo "the backlog was not listed"; cat "$TMP/server.log"; exit 1; }

# Server 2: as a GitHub App, against the stand-in.
command -v openssl > /dev/null || { echo "openssl is needed to make the App key" >&2; exit 2; }
openssl genrsa -out "$TMP/app.pem" 2048 2> /dev/null
openssl rsa -in "$TMP/app.pem" -pubout -out "$TMP/app.pub.pem" 2> /dev/null
node --experimental-strip-types e2e/github-standin.ts --port 18092 --public-key "$TMP/app.pub.pem" > "$TMP/github.log" 2>&1 &
GH_PID=$!
for _ in $(seq 1 50); do
  curl -s -o /dev/null http://127.0.0.1:18092/_standin/calls && break
  sleep 0.2
done
RUBATO_BIND=127.0.0.1:18091 RUBATO_PUBLIC_URL=http://127.0.0.1:18091 \
  RUBATO_DATABASE_URL="sqlite://$TMP/app.db?mode=rwc" RUBATO_SESSION_SECRET=e2e \
  RUBATO_GITHUB_API_URL=http://127.0.0.1:18092 RUBATO_GITHUB_WEB_URL=http://127.0.0.1:18092 \
  GITHUB_CLIENT_ID=Iv1.e2e GITHUB_CLIENT_SECRET=e2e-secret \
  RUBATO_TOKEN_KEY=0707070707070707070707070707070707070707070707070707070707070707 \
  RUBATO_GITHUB_APP_ID=12 RUBATO_GITHUB_APP_PRIVATE_KEY_FILE="$TMP/app.pem" RUBATO_GITHUB_APP_INSTALLATION_ID=34 \
  RUBATO_OPERATORS=1001 \
  RUBATO_MAP_REPO=m0x6A/rubato RUBATO_MAP_FILE="$ROOT/docs/design/rubato-map.yml" \
  RUBATO_WEB_DIST="$PWD/dist" RUBATO_GITHUB_POLL_SECS=5 RUST_LOG=info \
  "$BIN" > "$TMP/app-server.log" 2>&1 &
APP_PID=$!
for _ in $(seq 1 50); do
  curl -sf http://127.0.0.1:18091/api/health > /dev/null 2>&1 && break
  sleep 0.2
done
curl -sf http://127.0.0.1:18091/api/health > /dev/null || { echo "the App server did not start"; cat "$TMP/app-server.log" "$TMP/github.log"; exit 1; }
# ADR 0088: only invited people and operators log in. The seed made tenant `default` with
# installation 34 and no admin. The stand-in's `member` (GitHub user 1001) is the operator here
# (RUBATO_OPERATORS=1001): it logs in through the stand-in, as a browser would, and names itself
# the tenant's admin on the operator's route. `outsider` (1002) is invited nowhere; the members
# page invites and removes `newcomer` through the API (e2e/tenants.spec.ts).
APP=http://127.0.0.1:18091
JAR="$TMP/operator.cookies"
STATE=$(curl -s -c "$JAR" -o /dev/null -w '%{redirect_url}' "$APP/auth/github/login" | sed -n 's/.*[?&]state=\([^&]*\).*/\1/p')
curl -s -b "$JAR" -c "$JAR" -o /dev/null "$APP/auth/github/callback?code=code-member&state=$STATE"
NAMED=$(curl -s -b "$JAR" -o /dev/null -w '%{http_code}' -X POST -H 'content-type: application/json' \
  -d '{"login":"member"}' "$APP/api/admin/tenants/default/admins")
[ "$NAMED" = 204 ] || { echo "the operator could not name the e2e tenant's admin: HTTP $NAMED"; cat "$TMP/app-server.log" "$TMP/github.log"; exit 1; }
# Its first poll tick lists the open issues as the installation.
for _ in $(seq 1 50); do
  curl -s http://127.0.0.1:18092/_standin/calls | grep -q '/repos/m0x6A/rubato/issues' && break
  sleep 0.2
done

RUBATO_E2E_URL=http://127.0.0.1:18090 RUBATO_E2E_APP_URL=http://127.0.0.1:18091 RUBATO_E2E_GITHUB_URL=http://127.0.0.1:18092 \
  RUBATO_E2E_REPO="$TMP/rubato.git" \
  pnpm exec playwright test "$@" || {
    status=$?
    [ -n "${RUBATO_E2E_KEEP_LOG:-}" ] && cp "$TMP/server.log" "$RUBATO_E2E_KEEP_LOG"
    echo "--- server log ---"; tail -n 60 "$TMP/server.log"
    echo "--- App server log ---"; tail -n 60 "$TMP/app-server.log"
    echo "--- GitHub stand-in log ---"; tail -n 20 "$TMP/github.log"
    exit "$status"
  }
# For reading the server's log after a passing run: RUBATO_E2E_KEEP_LOG=<file>.
[ -n "${RUBATO_E2E_KEEP_LOG:-}" ] && cp "$TMP/server.log" "$RUBATO_E2E_KEEP_LOG"
exit 0
