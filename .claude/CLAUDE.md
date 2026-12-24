# Working in this repository

**It is public.** Everything here, history and pull requests included, can be read by anyone. Never
write: secrets, internal host names, private names, references to private issues or repositories, data
of a real player, or how a decision was discussed. Keep pull request texts short, factual and neutral.

- Read `docs/SPEC.md` first. A change of behaviour changes it in the same pull request, and also
  `docs/protocol.md`, `README.md` and `NOTICE` if it makes them false.
- `docs/protocol.md` is the contract with the web applications. A test compares its examples, codes and
  vectors with `crates/protocol`.
- The program never calls the action service of the game, except the list that tests the passphrase, and
  no message may name an action. The continuous integration looks for it in the final program.
- Never print a received value, a passphrase, a key, a link or a record.
- Windows calls and `unsafe` live only in `crates/bridge/src/windows`.
- What Windows does not answer counts as a refusal, never as a permission.
- A file is replaced only when its content cannot be read, never because it is busy.
- Do not change `builds` in `crates/schema/sdk.toml` without running the program with that build:
  `README.md`, "Update to a new SDK tag".
- A new test enters the plan of the continuous integration by itself. Never add a step that runs tests, nor
  a list of them: `.github/test-plan.toml` is the only configuration, and `Test` is the check of a merge.
  Only the tests of the scripts and `scripts/test_install.ps1` are outside. No examples in `///` comments.
- The package registers the scheme and nothing else: no service, no scheduled task, no administrator.
- Workflows: only GitHub-hosted runners, `pull_request` and never `pull_request_target`, no secret,
  `permissions: contents: read`, actions pinned by commit. Only the jobs of a release may ask for more.
- Work in a branch, with a pull request to `main` and squash. Tests first, at least 90 % of the changed
  lines covered.
