# Changes, releases and deployment

How a change gets from a branch to the running server. Installing a deployment for the first
time is in [`deploy/README.md`](../deploy/README.md).

```
branch ─▶ pull request ─▶ checks ─▶ merge to main ─▶ release vX.Y.Z ─▶ podman auto-update
```

## Pull requests

- **`main` takes no direct pushes.** A repository rule refuses them ("Changes must be made
  through a pull request"); every change arrives through a pull request. No review is
  required to merge.
- **One pull request, one change.** It's squash-merged, so it becomes one commit on `main`
  whose subject is the pull request's title. That commit is what the release is built from.
- **Merges go through the merge queue.** *Merge when ready* queues a pull request; the
  queue puts it on top of the latest `main` (and whatever is ahead of it), runs the checks
  there, and merges it if they pass. Nobody rebases by hand.
- **Everything that belongs together lands together:** an API change, the regenerated spec
  and SDKs (`just spec`, `just sdk`) and the clients that use them (design §16.1).
- **Docs change with the code.** A pull request that changes behavior updates
  [`design.md`](design.md), which describes what's built, and [`ai.md`](ai.md) or
  [`ux.md`](ux.md) where they're affected.
- **Docs name parameters, never their values.** A threshold, window, limit or default is
  written as its constant (or setting), linked to where it's defined, so changing the value
  never edits a doc.
- Issues follow [`issues.md`](issues.md); a pull request that fixes one says so
  (`Fixes #N`), and merging closes it.

## Checks

The `ci` workflow checks a pull request, again in the merge queue on top of `main`, and
`main` once more after the merge. Each area
runs only when its part of the repository changed (a change to `ci.yml` runs them all):

| Area | Runs when these change | Jobs |
|---|---|---|
| server | `server/`, `api/`, `deploy/`, `web/`, `justfile`, `Containerfile` | `server` (`just check`), `image` (builds and smoke-tests both images) |
| web | `web/`, `api/`, `justfile` | `web` (`just web-check`) |
| python | `python/`, `api/`, `justfile`, the CLI's packaging in `deploy/` | `python` (`just python-check`), `deb`, `brew` |

They run the same `just` recipes as a local checkout, so a change that passes locally
passes in CI. The last job, `gate`, passes only if every job that ran passed; it's the one
check the repository rule requires, so a pull request merges only when all of them pass.

## Versions

- **One version for everything** (server, web app, SDKs, CLI, migration tool), and it lives
  only in git tags `vX.Y.Z`. Nothing in the repository holds it: builds read it from git
  (`deploy/version`; `hatch-vcs` for Python), so a release never edits a file.
- On a release tag a build reports `X.Y.Z`; anywhere else, `X.Y.Z-dev.N+g<commit>` (N
  commits after the last release), plus `.dirty` with uncommitted changes. `just version`
  shows it, and `/version` reports the running server's, with its schema version.
- **The pull request's labels pick the bump:**

  | Label | Bump | Example |
  |---|---|---|
  | `release:major` | major | 0.27.0 → 1.0.0 |
  | `release:minor` or none | minor | 0.27.0 → 0.28.0 |
  | `release:patch` | patch | 0.27.0 → 0.27.1 |

  The largest bump wins on one pull request. Dependabot's pull requests are always a
  patch, whatever their labels. Labels are read when the release runs, so they can be
  changed up to the merge.

## Releases

**Every merge to `main` is a release.** The `release` workflow runs on each push to `main`:

1. **Pick the version** (`deploy/release-version`): the last release's version, bumped
   once by the largest bump among the pull requests merged since. Usually that's one pull
   request; if several merged while a release was running, the next release covers them
   all.
2. **Tag the merge commit** `vX.Y.Z`, locally.
3. **Stamp** the server image the merge queue built from the merge commit (the web app's
   static build inside it) with the version, building it only if the queue has none; build
   the backup image, and **smoke-test** both (`deploy/tests/image-smoke.sh`).
4. **Build the Python packages** (SDK, CLI, migration tool) at that version, and the CLI's
   **Debian package** (`deploy/build-cli-deb`), installed on Debian 13 to check it runs
   (`deploy/tests/cli-deb-smoke.sh`), and the Python workspace's source tarball, which the
   CLI's Homebrew formula installs from (`deploy/build-python-source`).
5. **Push the tag,** then **publish** both images to GitHub's container registry as
   `X.Y.Z`, `X.Y` and `latest`, and create the **GitHub Release** `vX.Y.Z` with the Python
   packages, the `.deb` and the tarball attached and notes generated from the merged pull
   requests.
6. **Notify** [debian-repo](https://github.com/honkeandpastrami/debian-repo), which
   publishes the `.deb` to the apt repository, and **commit the CLI's formula** to
   [homebrew-tap](https://github.com/honkeandpastrami/homebrew-tap)
   (`deploy/exchequer-cli-formula`). Both use the `RELEASE_PUBLISH_TOKEN` secret, a
   fine-grained token with *Contents: read & write* on those two repos; it expires yearly.

Pull requests check that the `.deb` installs on Debian 13 and the formula installs on macOS
(`deploy/tests/cli-formula-smoke.sh`), so a release doesn't find out first.

The tag is pushed only after everything is built and tested, so a failed release leaves
no tag behind. Running the failed workflow again picks the same version; a run on a commit
already tagged reuses its tag. Releases run one at a time.

The images are public: they hold code, never household data (design §16.1).

## Deployment

The server runs the newest release; nothing is built on it (design §14).

- **Updating.** The API's quadlet has `AutoUpdate=registry`: `podman-auto-update.timer`
  pulls a new `latest` and restarts the API on it, overnight. To update now:

  ```sh
  podman auto-update
  ```

  The backup quadlet has `Pull=newer`, so each backup uses the newest release too.
- **Schema migrations run at startup,** each in its own transaction. A migration that
  checks existing data (e.g. that every income and expense has a category) refuses to run
  while the data fails it; the server then doesn't start, the database is left as it was,
  and `podman auto-update` rolls back to the previous image, since the new one never
  became healthy. Fix the data through the API on the running version first, then update.
- **Check it** after an update: `curl -s http://127.0.0.1:7438/version` names the release
  and the schema version, and `journalctl --user -u exchequer-server` has the startup.
- **Going back.** Set the quadlet's `Image=` to the release's version tag
  (`…/exchequer-server:0.27.0`) and restart. A server refuses a database migrated past its
  own schema, so going back across a migration also means restoring the backup taken
  before it (`deploy/restore`, [`deploy/README.md`](../deploy/README.md#restore)); backup
  file names carry the schema version for that.
- If a release can't be pulled, `deploy/build-images` builds both images from a checkout
  under the same names; the next release replaces them.
