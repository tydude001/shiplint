# CLAUDE.md — shiplint

`shiplint` is a Linux packaging linter: a CLI that unpacks built `.rpm`, `.deb` and
AppImage artifacts and checks their declared dependencies, glibc floor and directory ownership
against what the ELF binaries actually need, per target distro.

- The design, scope, replay corpus and milestones are in [docs/PLAN.md](docs/PLAN.md). Read it before
  any work here. Each milestone has a done-criterion; a milestone is finished only when it passes.
- **Open work and status live in the wiki README's Open items table, slug `shiplint-plan`, and
  nowhere in this repo.** No status lines, TODO lists or progress notes in these files.
- The replay corpus's expected findings come from recorded evidence. Never edit an expectation to
  match tool output; report the disagreement instead.
- This repo is public: a push to `origin` is mirrored to GitHub. No personal details, hostnames,
  LAN IPs or private paths in committed files or commit messages. Never commit on the GitHub side,
  by hand or from CI: the mirror overwrites it.
