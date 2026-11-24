# Stormcrow

A small Getting Things Done app for ByWater Solutions staff. Everyone gets
their own **Inbox**, **Backlog** and **Focus**, plus **Done**.

- A task has a title, a markdown body with clickable links, a priority, and
  values for custom fields you define, such as repeatable links to Zoho
  tickets, Slack threads and Claude sessions.
- Five priorities, from low to high: **No rush**, **Soon**, **This week**,
  **Today**, **Now**. Each list shows the most urgent first, then your own
  order.
- You can send a task to a colleague's Inbox with a priority you choose. You
  can then follow it under **Sent**: you see which list it is on, but none of
  their edits.
- Siri: "Hey Siri, Add to Stormcrow" puts what you say in your Inbox.
- Your open Zoho Desk tickets and Zoho Projects tasks can arrive in your
  Inbox by themselves.
- Use it in any browser, or install it as an app on a Mac, PC, iPhone, iPad
  or Android phone. It keeps working offline, and changes sync when the
  connection is back.

It is the successor to the single-user `gtd` desktop app, and imports that
app's data folder.

## Running it locally

You need Docker. Everything runs from the real image:

```sh
docker compose up --build
```

Then open <http://localhost:8080> in Chrome or Firefox. Compose runs:

- PostgreSQL
- `migrate`, which brings the schema up to date, then exits
- two app replicas, `app1` and `app2`
- `proxy`, a Caddy load balancer in front of the replicas on port 8080
- `oidc`, a mock OpenID Connect provider standing in for Google, on port 8099

The mock provider shows a form instead of a Google login. Enter any user name
and, as claims:

```json
{"email": "you@bywatersolutions.com", "email_verified": true, "hd": "bywatersolutions.com", "name": "Your Name"}
```

Leave out `hd`, or use another domain, to see someone outside ByWater refused.
The provider is reached at `oidc.localhost`. Chrome and Firefox resolve that
to your machine; Safari doesn't, so use one of the others.

`scripts/smoke.sh` checks a running instance end to end: two sign-ins and a
refused outsider, sending a task between them, the Sent view, and capture.

### Working on the code

The server is Rust (axum, sqlx). The frontend is Vue 3 and TypeScript, built
with Vite.

Tests need PostgreSQL and the mock provider, which `compose.test.yaml` starts:

```sh
docker compose -f compose.test.yaml up -d
export DATABASE_URL=postgres://stormcrow:stormcrow@localhost:55432/stormcrow
export STORMCROW_TEST_OIDC_ISSUER=http://localhost:8098/default

cargo test                                   # server
cargo clippy --all-targets -- -D warnings
(cd frontend && npm ci && npm test)          # frontend
```

For frontend work with hot reload, run the compose stack and then
`cd frontend && npm run dev`. Vite serves on <http://127.0.0.1:5173> and passes
`/api` and `/auth` through to the stack on port 8080.

The API contract is `openapi.json`, generated from the server code. After
changing an endpoint, regenerate it and the frontend's types:

```sh
cargo run -q -- openapi > openapi.json
(cd frontend && npm run api:types)
```

CI fails if either is out of date.

## Configuration

Everything comes from environment variables, and `.env.example` documents
each one. Each secret can instead be read from a file named by the same
variable plus `_FILE`, such as `DATABASE_URL_FILE=/run/secrets/database_url`.
The server checks all of them at startup and lists every problem at once.

| Variable | Required | What it is |
|---|---|---|
| `DATABASE_URL` | yes | PostgreSQL connection string. Secret. |
| `PUBLIC_URL` | yes | The address people use, such as `https://stormcrow.example.org`. Must be https except on localhost. |
| `OIDC_ISSUER_URL` | yes | `https://accounts.google.com` for Google |
| `OIDC_CLIENT_ID` | yes | From the OAuth client |
| `OIDC_CLIENT_SECRET` | yes | From the OAuth client. Secret. |
| `OIDC_REQUIRED_CLAIM_VALUE` | yes | `bywatersolutions.com` |
| `OIDC_REQUIRED_CLAIM` | no | The claim that must hold that value. Default `hd`, Google's hosted domain. |
| `ENCRYPTION_KEY` | yes | 32 random bytes, base64, encrypting Zoho credentials. `openssl rand -base64 32`. Secret. |
| `PORT` | no | App and API port. Default 8080. |
| `METRICS_PORT` | no | Prometheus metrics port. Default 9090. Keep it off the public proxy. |
| `TRUSTED_PROXIES` | no | CIDRs whose `X-Forwarded-For` is believed when logging client addresses |
| `SIRI_SHORTCUT_URL` | no | The shared Siri Shortcut's iCloud link, shown in Settings |
| `SESSION_IDLE_DAYS`, `SESSION_MAX_DAYS` | no | Session lifetime. Defaults 14 and 30. |
| `SESSION_RECHECK_MINUTES` | no | How often the identity provider is asked whether each person is still allowed in. Default 60. |
| `DATABASE_MAX_CONNECTIONS` | no | Default 10 per replica |
| `LOG_LEVEL` | no | Default `info` |

## Deploying

The image is the only supported way to run Stormcrow. CI builds one image per
commit, tagged with the commit SHA, and that same image is promoted from one
environment to the next.

- **Migrations** run as a separate step, before each release:
  `stormcrow migrate` in the same image with the same environment. Serving
  never changes the schema. `/readyz` stays unready while the schema is
  behind.
- **Replicas** hold no state, so run as many as you like behind any load
  balancer. Sessions, sign-ins in progress and rate limits all live in
  PostgreSQL.
- **TLS** ends at your reverse proxy. The app speaks plain HTTP on `PORT` and
  builds cookies and redirects from `PUBLIC_URL`. When `PUBLIC_URL` is https
  it sends `Strict-Transport-Security` itself.
- **Health:** `GET /livez` says the process is up. `GET /readyz` says the
  database answers and the schema is current; route traffic on this one.
- **Shutdown:** on SIGTERM the app stops accepting connections, lets
  in-flight requests finish, and exits. Allow about 30 seconds.
- **Logs:** JSON lines on stdout. Each line carries a request ID, and no line
  contains task content or tokens.
- **Metrics:** Prometheus text format at `/metrics` on `METRICS_PORT`. Covers
  request counts and latency by route and status, plus
  `stormcrow_tasks_created_total` by source, `stormcrow_submissions_sent_total`
  and `stormcrow_signins_total` by result.
- The container runs as a non-root user and writes nothing to disk, so it can
  run with a read-only root filesystem.

### Signing in with Google

1. In the Google Cloud console, under **APIs & Services**, set up the OAuth
   consent screen with user type **Internal**. Only accounts in the Workspace
   can then use it at all.
2. Create an **OAuth client ID** of type **Web application**. Add the
   authorized redirect URI `PUBLIC_URL` + `/auth/callback`, for example
   `https://stormcrow.example.org/auth/callback`.
3. Set `OIDC_ISSUER_URL=https://accounts.google.com`, set the client ID and
   secret, and set `OIDC_REQUIRED_CLAIM_VALUE=bywatersolutions.com`.

Stormcrow asks Google to offer only ByWater accounts. It doesn't rely on
that, though: it lets someone in only if the verified ID token says
`hd: bywatersolutions.com` and `email_verified: true`. People are identified
by Google's stable `sub` claim, so a renamed account keeps its lists.

### When someone leaves

Nothing needs doing in Stormcrow. Every `SESSION_RECHECK_MINUTES` it asks the
provider again about each person who is using it, by renewing the refresh
token it was given at sign-in and checking the same claims. Once Google
refuses, because the account is suspended or deleted or no longer in the
domain, that person is signed out everywhere and their capture tokens stop
working. Their lists are kept, and come back if they can sign in again.

If the provider can't be reached, people already signed in carry on for up to
24 hours, then are turned away until it answers. Refresh tokens are stored
encrypted with `ENCRYPTION_KEY`.

Google only hands out a refresh token when asked for offline access, which
Stormcrow does. If a sign-in comes back without one, Stormcrow sends the
person round once more through Google's consent screen to get it.

## Using it

### In a browser, or installed

Stormcrow works in any current browser with nothing installed. To install it:

- **Chrome or Edge, on desktop or Android:** use the install button in the
  address bar, or the menu item *Install Stormcrow* (*Add to Home screen* on
  Android).
- **Safari on a Mac:** File, then *Add to Dock*.
- **iPhone or iPad:** Safari's Share button, then *Add to Home Screen*.

Installed, it opens in its own window and starts offline. In Firefox on
desktop, which can't install web apps, it still works offline in a tab once
it has loaded.

Offline, your lists are on the device, and new tasks and edits are saved
there and sent when Stormcrow can be reached again. If a task was changed
somewhere else in the meantime, you choose: keep yours or take theirs.
Signing out deletes everything the device kept.

### Moving from the old GTD app

Zip the old app's data folder, the one holding `fields.yaml` and `tasks/`,
and import it in Settings, under *Import and export*. Every task keeps its id,
lists, order, timestamps and custom fields. Front-matter keys Stormcrow
doesn't use are kept and come back in an export. Importing the same folder
again skips the tasks you already have.

*Export* downloads the same format at any time.

### Siri

In Settings, under *Siri and capture tokens*, create a token and follow the
steps shown there. A capture token can only add to your own Inbox, and
revoking it stops it at once. The Shortcut itself is built once and shared;
[docs/siri-shortcut.md](docs/siri-shortcut.md) has the steps.

Anything that can send an HTTP request can use a token the same way:

```sh
curl -H "Authorization: Bearer scw_..." -H "Content-Type: application/json" \
  -d '{"text": "Call Banning back", "priority": "today"}' \
  https://stormcrow.example.org/api/v1/capture
```

### Syncing from Zoho

Stormcrow can bring in the Zoho Desk tickets and Zoho Projects tasks
assigned to you. It only reads from Zoho and never changes anything there.

1. In the [Zoho API console](https://api-console.zoho.com/), add a
   **Self Client**. Under *Generate Code*, enter the scopes
   `Desk.tickets.READ,Desk.basic.READ,ZohoProjects.portals.READ,ZohoProjects.tasks.READ`
   and create a code.
2. Swap the code for a refresh token within its time limit:

   ```sh
   curl -X POST https://accounts.zoho.com/oauth/v2/token \
     -d grant_type=authorization_code -d client_id=... -d client_secret=... -d code=...
   ```

3. In Stormcrow's Settings, under *Zoho*, save the client ID, client secret
   and refresh token. Then, under *Sync from Zoho*, turn on Desk tickets,
   Projects tasks, or both.

How it behaves:

- Every open ticket assigned to you, in any status of the Open or On Hold
  type, and every open project task you own arrives at the top of your
  Inbox, with a link back to Zoho. The priority comes from Zoho: Low is
  No rush, Medium is Soon, High is This week, and Urgent or Time sensitive
  is Today.
- After that the task is yours to move, reprioritize and edit. The sync
  keeps its link label current, and its title too until you rename it.
- When a ticket is closed, a project task completed, or either is
  reassigned or deleted, the task moves to Done and its link says why. A
  ticket reopened while its task is still in Done comes back to the Inbox.
  A task you delete stays deleted.
- Stormcrow checks at most every five minutes for each person, and only
  while it is open on one of their devices. *Sync now* in Settings checks
  straight away.
- Zoho Projects identifies people by an id its API won't look up, so the
  first sync finds you among the owners of open tasks by your email
  address. Until you own an open task, nothing arrives from Projects. If
  you belong to more than one portal, set the portal ID in Settings.

Problems from the last sync, such as an expired token or a missing scope,
are shown in Settings.

### Keyboard

| Key | Action |
|---|---|
| `n` or `/` | capture a new task in the current list |
| `j` `k` or arrows | move the selection |
| `Enter` | edit the selected task's title |
| `Esc` | leave the field you are typing in |
| `1` `2` `3` `4` or `i` `b` `f` `d` | move the selected task to Inbox, Backlog, Focus, Done |
| `+` `-` | raise or lower the selected task's priority |
| `e` | cycle the body between edit, split and preview |
| `⌘ Enter` | save now |
| `Delete` twice | delete the selected task |
| `⌘ ,` | Settings |

Drag rows to reorder them within a priority, or drop a row on a list name to
move it.

## Design notes

Stormcrow follows Kevin Hoffman's *Beyond the Twelve-Factor App*:

| Factor | Here |
|---|---|
| One codebase, one app | This repository builds one image |
| API first | `openapi.json` is the contract; the frontend's types come from it, and CI checks both |
| Dependency management | Both lockfiles committed, Rust toolchain pinned, base images pinned by digest |
| Design, build, release, run | One image per commit, configuration only at run time |
| Configuration, credentials and code | Environment variables, with `_FILE` for secrets, all checked at startup |
| Logs | JSON on stdout |
| Disposability | Starts in well under a second, drains on SIGTERM, and every write is one transaction |
| Backing services | PostgreSQL, the OIDC provider, and Zoho Desk and Projects, each a configured URL |
| Environment parity | Compose runs the real image, the same PostgreSQL major version, and a stand-in OIDC provider |
| Administrative processes | Only `stormcrow migrate`, run once per release. The book prefers none at all; housekeeping such as clearing expired sessions happens as a side effect of ordinary requests, and Zoho syncs run when a client asks, so nothing needs a timer. |
| Port binding | `PORT` |
| Stateless processes | Everything is in PostgreSQL. Each replica caches Zoho access tokens in memory, which only saves calls. |
| Concurrency | Scale by adding replicas |
| Telemetry | Health endpoints, request metrics, and counters for captures, sends and sign-ins. No tracing yet. |
| Authentication and authorization | OIDC sign-in limited by a verified claim and re-checked with the provider every hour; every query is scoped to the signed-in user; capture tokens can only capture |
