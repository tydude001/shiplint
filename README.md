# shiplint

A linter for built Linux packages. It reads `.rpm`, `.deb` and AppImage files and compares what
they declare with what their ELF binaries need, on each target distro.

It looks for the failures that a hand-written dependency list produces:

- a library the binaries need or load at runtime that is not declared;
- a missing or wrong glibc floor, including a floor on the wrong library;
- an rpm that owns a directory belonging to the distro's `filesystem` package.

It only reads the packages. Nothing is installed or run, it uses no network, and it needs no
package tools on the host.

## Build

Rust 1.90 or newer:

```sh
cargo build --release -p shiplint
```

For a static binary that runs on any x86_64 Linux:

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release -p shiplint --target x86_64-unknown-linux-musl
```

## Use

```sh
shiplint check app.rpm app.deb app.AppImage
```

One line per finding, then a count and the dates of the tables used. Shortened output for a real
rpm:

```text
SL103 needed-undeclared app.rpm: libm.so.6 is needed by /usr/bin/photocraft, /usr/bin/photocraft-cli (not covered on fedora-43, ...)
SL201 glibc-floor-missing app.rpm: no glibc floor is declared, but libm.so.6 GLIBC_2.35 is needed for hypot, hypotf; it installs but cannot run on rocky-8, rocky-9
SL301 owns-base-dir app.rpm: /usr/share/mime is owned by the filesystem package on leap-15.6, leap-16.0, tumbleweed; its mode differs from 0755 on leap-16.0, tumbleweed
```

| Option of `check` | Meaning |
|---|---|
| `--format json` | machine-readable report, with `schema_version` and evidence per finding |
| `--fail-on <info\|warning\|error>` | the severity that makes the exit code 1 (default `error`) |
| `--target <id>` | check against this distro only; repeatable |
| `--config <file>` | a `shiplint.toml`: the SL104 level and waivers |
| `--tables <dir>` | use these distro tables instead of the built-in ones |

`shiplint inspect <artifact>` prints what was read from a package, as JSON.

| Exit code | Meaning |
|---|---|
| 0 | no finding at or above `--fail-on` |
| 1 | at least one such finding |
| 2 | usage error, or an artifact could not be read or checked |

Each code is described in [docs/CHECKS.md](docs/CHECKS.md).

## Distros

Debian 12 and 13, Ubuntu 22.04, 24.04 and 26.04, Fedora 43 and 44, Rocky 8, 9 and 10 (as a
stand-in for RHEL), openSUSE Leap 15.6, 16.0 and Tumbleweed. x86_64 and aarch64 everywhere;
riscv64 for some.

The tables are generated from public repository metadata and built into the binary, so a binary
knows the distros as they were when it was built.

## Limits

- SL104 reads library names out of binaries. It is a heuristic, and a warning by default.
- The tables cover a watch list of common desktop libraries (`data/watch.toml`), not every
  library. Outside the list, an rpm is covered only by declaring the soname itself, and a deb
  finding is only info.
- Only the repositories of a default install are read.
- Coverage errs towards silence: an alternative counts what any branch provides.
- It does not replace `rpmlint` or `lintian`, and does not check package names in dependencies or
  `.desktop` entries.

## Development

```sh
cargo test                 # no network
cargo xtask data           # rebuild the distro tables from repository metadata
cargo xtask replay         # run the tool on pinned real releases; needs podman and network
cargo xtask portable       # compare the static binary with the host's on the same files
scripts/update-tables.sh   # rebuild the tables and commit any change; run before a release
```

The design and the evidence behind each check are in [docs/PLAN.md](docs/PLAN.md).

Contributions: `rpmlint`, `lintian` and similar GPL tools may be studied for behaviour, but no
code may be copied from them.

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
