# Working in this repo

[`docs/design.md`](docs/design.md) maps the pieces and links the other docs;
[`docs/deployment.md`](docs/deployment.md) covers pull requests, checks and releases.

## Writing

For docs, code comments, pull requests and text in the app:

- **Write only what the reader needs to act or decide.** Not how it works inside, why it was
  built that way, or cases that can't happen.
- **No history.** Delete what no longer applies, one-off migration steps included: git has it.
- **Say it once.** If the code, the app or another doc says it, link it or leave it out.
- **Edit, don't append.** Change the sentence that's already there. Most changes need no new
  text in any doc.
- **A comment** says what the code can't, in a line or two.
- **A pull request** says what changes for the user, and what to do when upgrading.
- [`deploy/README.md`](deploy/README.md) has only commands and settings every operator needs.
  Anything optional goes in its own file, with one line linking it.

Each doc has a word limit in [`docs/limits`](docs/limits), checked in CI. Over it, cut.
Raise a limit only if the user agrees, and say so in the pull request.
