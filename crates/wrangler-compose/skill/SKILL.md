---
name: wrangler-compose
description: Run, inspect, stop, back up and restore Cloudflare Workers projects described by wrangler-compose.yaml. Use whenever a project has a wrangler-compose.yaml and a task starts its services locally, reads their logs, applies D1 migrations, or removes, backs up or restores an environment.
---

# Cloudflare services through wrangler-compose

Projects with a `wrangler-compose.yaml` are run with `wrangler-compose`, not with `wrangler dev`,
`wrangler deploy` or `wrangler d1 migrations apply` directly. The file lists services like docker compose
(`type: worker`, `d1`, `r2`, `kv`, `queue`, `codemagic`); differences between environments come only from `${VAR}`
values in the environment or `.env.<env>`. `--env local` runs everything on this machine; any other name is a
remote environment on Cloudflare (needs `wrangler login` once: `nv run wrangler login` where nv is installed,
otherwise `npx wrangler login`). wrangler-compose works with or without nv; without it, it uses the `node` and `npm`
on PATH and puts the dependencies in from `package-lock.json` itself.

| To do this | Type |
|---|---|
| Start every service locally (rebuilds on source changes, Ctrl-C stops) | `wrangler-compose --env local up` |
| Check that the Workers build | `wrangler-compose --env local build` |
| See what runs, its URLs and pending D1 migrations | `wrangler-compose --env local ps` |
| Read logs tagged with the service name | `wrangler-compose --env local logs [-f] [service…]` |
| Stop the local services (data stays) | `wrangler-compose --env local down` |
| Back up D1, R2 and KV to `backups/` | `wrangler-compose --env local backup` |
| See what any command would do, changing nothing | add `--dry-run`, e.g. `wrangler-compose --env local --dry-run up` |

- `up` stays in the foreground; run it in the background when you need the terminal, and stop it with `down`.
- For a remote environment, run `--dry-run up` first and show the user what it would create and deploy.
  The first `up` of a new environment and `up --purge` ask the user to retype the environment name; a dropped
  Durable Object class (or a dropped Worker that has one) asks to delete, keep or stop. `up` deletes this
  environment's Workers the compose file no longer has; deploying is visible to others, so confirm before `up` to an environment the
  user did not name.
- `down --purge` and `restore --drop` delete data and ask the user to retype the environment name.
  They refuse to run without a terminal, so do not try to pipe an answer in. You may run them with
  `--dry-run` to show what would be deleted; ask the user to run the real command.
- Behaviour settings (bindings, vars, routes, crons) belong in `wrangler-compose.yaml`, not in a
  Worker folder's Wrangler config; that config may only hold build settings.
- A Worker's static files: `assets: ./site`, or a mapping with `directory` and Wrangler's `assets` settings
  (`not_found_handling: none | 404-page | single-page-application`, `html_handling`, `run_worker_first: true |
  ["/api/*"]`, `binding: ASSETS` for `env.ASSETS.fetch()`). For a single-page application use
  `not_found_handling: single-page-application` instead of serving `index.html` from the Worker's code.
- A Worker's non-secret values go in its `environment` and its secrets in its `secrets`, both as in docker
  compose (`NAME: value` or a list). A secret's value must be `${VAR}`; values come from `.env.<env>`.
  Never print, commit or copy secret values.
- Remotely, a secret that already exists is not set again (its value cannot be read back): after changing a
  value in `.env.<env>`, run `up --update-secret`. The same goes for Codemagic's Secure values.
- A `type: codemagic` service registers the environment's Codemagic app on the first remote `up` (with the
  retype) and writes `CODEMAGIC_APP_ID` into `.env.<env>`, then puts the compose file's `groups` into its
  variable groups; `down` deletes those groups only (the app and the id stay);
  `down --purge` deletes the app too and removes the `CODEMAGIC_APP_ID` line. The repository is
  the URL of origin in git's config of the compose file's folder (`repository` is not used). A github.com repository is read from GitHub first (a private one with
  `GITHUB_TOKEN` or git's credential; never print it); no SSH key is used. If Codemagic's GitHub App does not
  reach the repository, `up` deletes the app it just registered and stops: the user installs the App, then
  `up` again. Codemagic holds one app per repository: if one exists, `up` stops and names its id; ask the
  user before writing it to `CODEMAGIC_APP_ID`. It also needs `CODEMAGIC_API_TOKEN` from the user; never
  print it. Nothing happens locally, and its variables need no value in `.env.local`.
  A compose file with only a codemagic service needs no Node, Wrangler, `package.json` or Cloudflare
  login: remote `up`, `down` and `ps` handle Codemagic alone.
- `${WC_R2_<SERVICE>_S3}` in a Worker's `environment` is the bucket's S3-compatible endpoint, filled in by
  the tool for local and remote; do not write endpoints per environment by hand.
- `${WC_R2_<SERVICE>_S3_KEY}` / `${WC_R2_<SERVICE>_S3_SECRET}` in a Worker's `secrets` are the local S3 keys
  (random per project, in `.wrangler/compose/local/s3-keys.json`). Never print or copy them. Remotely the
  tool cannot make R2 keys: write `${R2_KEY:-${WC_R2_<SERVICE>_S3_KEY}}` with `R2_KEY` in `.env.<env>`.
- A remote environment needs `CLOUDFLARE_ACCOUNT_ID=<account id>` in its `.env.<env>`; every remote command,
  even `--dry-run`, stops without it or when the environment variable differs. Ask the user for the ID;
  do not pick an account yourself.
- `context: <folder>` at the top points at the folder whose `package.json` holds Wrangler, when the compose
  file lives elsewhere (e.g. a `deploy/` folder).
- For any other Wrangler command, use `nv run wrangler …` where nv is installed, otherwise `npx wrangler …`, so the
  project's locked Wrangler version is used.
- `wrangler-compose self update` replaces wrangler-compose (and nv in the same folder) with the latest release;
  `wrangler-compose install skill` installs this skill.
