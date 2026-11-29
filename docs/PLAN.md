# shiplint: design plan (v0.1)

`shiplint` is the name (decided in § 7). The tool reads built `.rpm`, `.deb` and AppImage files and checks what they declare against what their ELF binaries need, for each target distro.

Written 2026-11-27. Facts marked **(unverified)** were not checked against a source. Everything else was checked on that date at the URL given.

## 1. Problem

The Crafting Apps (pure-Rust winit/wgpu desktop apps under `github.com/storytold`) package with nfpm. nfpm builds RPMs without rpmbuild, so rpm's automatic dependency generator never runs: the package carries only the requires that were written in `nfpm.yaml`. The SRPM path writes `AutoReqProv: no` outright ([nfpm `rpm/spec.go`](https://github.com/goreleaser/nfpm/blob/main/rpm/spec.go)). Every bug below comes from a hand-written list that disagrees with the binary.

The examples come from the private lab notes (`results/<dir>`). Each one was reproduced in containers.

### B1. Requires that name packages, not sonames

- VectorCraft 0.9.0's RPM requires `libxkbcommon` and `(vulkan-loader or libglvnd-egl)`. Those are Fedora package names. openSUSE calls them `libxkbcommon0`, `libvulkan1`, and `libglvnd`.
- zypper fails with `nothing provides 'libxkbcommon'`, exit 4. The launcher shows exit 4 as "error 4".
- In October 2026, seven app releases had this bug. The 0.8.0 releases of GridCraft, WordCraft, SoundCraft and DeckCraft did too.
- Source: `2026-10-11-vectorcraft-1275-rpm-deps`, `2026-10-14-crafting-apps-opensuse-rpm`, `2026-10-18-gridcraft-1849-leap16-rpm`.
- Recommends had the same bug (`libX11`, `libXcursor`, ...). Weak deps never block an install, but on Leap 15.6 none of the five were installed (`2026-11-12-soname-prs-recommends`).

### B2. Libraries loaded with dlopen and never declared

- winit and its helper crates load the X11 and xkbcommon libraries at runtime, so `DT_NEEDED` does not list them.
- With `libxkbcommon-x11.so.0` missing, GridCraft 0.19.1 panics on X11 with `Library libxkbcommon-x11.so could not be loaded.`
- With `libX11-xcb.so.1` missing, it exits with `XNotSupported(LibraryOpenError ...)`.
- The soname PRs as first written left `libxkbcommon-x11.so.0` uninstalled on Fedora 44, Tumbleweed and Leap 15.6.
- Source: `2026-11-18-soname-prs-loaded-libs`, `2026-11-18-soname-prs-x11-start`.

### B3. glibc floor missing, too low, or on the wrong library

- **Missing.** PhotoCraft 0.23.1's RPM declares no glibc floor. It installs on Rocky 9 (glibc 2.34), and then `photocraft-cli` fails with ``libm.so.6: version `GLIBC_2.35' not found``. The cause is two symbols, `hypot` and `hypotf` (`2026-11-18-photocraft-5686-rocky9`).
- **Wrong library.** VectorCraft 0.10.0 declares `libc.so.6(GLIBC_2.35)(64bit)`. RHEL 9's glibc 2.34 backports that version node in libc but not in libm. dnf upgrades glibc, installs the app, and the app cannot start (`2026-10-14-crafting-apps-opensuse-rpm`). This is checked in Rocky 9's repo metadata (§ 3.4).
- **Too low.** The riscv64 `.deb`s of FilmCraft 0.10.0, GridCraft 0.9.0, SoundCraft 0.10.0 and ArtCraft Launcher 0.6.1 declare `libc6 (>= 2.35)`. Their GUI binaries need `GLIBC_2.39`, for `pidfd_spawnp` and `pidfd_getpid` (`2026-10-21-riscv64-glibc-floor`). Upstream's `release.yml` now exports `GLIBC_FLOOR=2.39` for riscv64. Its own comment says an app that hard-codes 2.35 still declares 2.35 ([release.yml](https://github.com/storytold/craft-common-actions/blob/main/.github/workflows/release.yml)).

### B4. An RPM that owns a base directory

- All nine RPMs tested on 2026-10-14 own `/usr/share/mime` and `/usr/share/mime/packages` at mode 0755.
- openSUSE's `filesystem` package owns them at 0555.
- `rpm -U` refuses: `file /usr/share/mime ... conflicts with file from package filesystem-84.87-21.2`. zypper installs anyway, and leaves the system directory at 0755.
- wordcraft#5369 (merged 2026-11-05) fixed WordCraft by listing `/usr/share` files by name.
- Source: `2026-11-06-soname-prs-mime-dirs`.

### B5. A quoted `Exec=` that xdg-open skips

- The launcher writes `Exec="<path>" %F`.
- On desktops that xdg-utils does not recognise (Hyprland, Sway, COSMIC), `xdg-open` takes the first word with a plain `read`, so the quotes stay. `command -v` then fails, and the entry is skipped even when it is the default app.
- The quoting is spec-valid, so `desktop-file-validate` passes it. This was checked: desktop-file-utils 0.28-5.fc44 exits 0 on such a line.
- Fixed by craft-launcher#1454 (open on 2026-11-27).
- Source: `2026-11-13-linux-issue-triage`.

## 2. Scope

### v0.1 checks

| Code | Slug | Default |
|---|---|---|
| SL103 | `needed-undeclared` | error |
| SL104 | `dlopen-undeclared` | warning |
| SL105 | `declared-unused` | info |
| SL201 | `glibc-floor-missing` | error |
| SL202 | `glibc-floor-too-low` | error |
| SL203 | `glibc-floor-wrong-lib` | error |
| SL204 | `glibc-target-unsupported` | info |
| SL301 | `owns-base-dir` | error |

- **SL103.** A `DT_NEEDED` soname is not covered by any declared requirement. For a `.deb`, "covered" means the package that provides the soname appears in Depends.
- **SL104.** A soname that the binary loads at runtime (§ 3.3) is in neither Requires nor Recommends.
- **SL105.** A declared soname that no binary names. An example is `libXrandr.so.2`, which the soname PRs recommended. In an alternative (rpm's boolean `or`), naming any branch is enough: the other branches are not reported. For `(libvulkan.so.1()(64bit) or libEGL.so.1()(64bit))`, a package that names only `libEGL.so.1` gets nothing, and one that names neither gets both. Only the other branches are excused: the rest of a named `and` branch, and a separate declaration of the same soname, are still checked. A deb declares packages, not sonames, so its `|` never reaches this check.
- **SL2xx.** The newest `GLIBC_x.y` asked for, per library, compared with the declared floor. SL204 lists the target distros where the binary cannot run.
- **SL301** is RPM only. It fires when the package owns a directory that the target distro's `filesystem` package owns.

SL101 (`package-name-require`), SL102 (`package-name-recommend`) and SL401 (`exec-needless-quotes`) were planned and dropped before the first release. Their numbers are never reused.

- **B1, requires and recommends by package name,** is left to rpmlint's `explicit-lib-dependency`. It misses names such as `vulkan-loader`, and it does not know the target distros.
- **B5, the quoted `Exec=`,** is not checked.

What shiplint is for is what those tools did not report: neither lintian nor rpmlint reported the dlopen, glibc-floor, base-dir or SL103 bugs on the corpus (34 rpms and 10 debs, default configuration, 2026-11-27).

### Non-goals for v0.1

- Running or installing packages. Install tests stay in the replay harness (§ 5) and never run in the tool.
- Building packages. It reads them only.
- Checking declared package names, or `.desktop` entries.
- Any check rpmlint or lintian already does well.

### Left for v0.2

- A GitHub Action, which downloads the release binary and checks its sha256.
- Arch `.pkg.tar.zst`. The apps already ship it.
- Flatpak, including the tray bug.
- SARIF output for GitHub code scanning.
- An optional trace mode: start the binary with `LD_DEBUG=libs` in a container, to confirm dlopen findings.

## 3. Design

### 3.1 Pipeline

1. Detect the format from magic bytes, not from the extension.
2. Unpack it into a normalized model: declared relations, the file list with modes and types, the ELF files, and the `.desktop` files.
3. Run each check on the model with the distro tables.
4. Print findings as text or JSON, and exit with a code (§ 3.6).

### 3.2 Unpacking: libraries only

The dev host is an immutable distro, and the GitHub runners vary. So the tool shells out to nothing. The host has `rpm2cpio` but no `dpkg-deb`.

| Format | How it is read |
|---|---|
| RPM | `rpm` crate for header tags; own cpio reader for the payload |
| deb | `ar` + `tar` + gz/xz/zstd |
| AppImage | ELF runtime, then squashfs via `backhand` |

- The RPM header holds file modes, so SL301 needs no payload.
- The squashfs offset is the end of the runtime ELF's section headers.
- Compression, checked on 2026-11-27. GridCraft 0.19.1 x86_64: the RPM payload is gzip (level 9, cpio), the deb's control and data tars are gzip, and the AppImage is squashfs 4.0 with zstd and 128 KiB blocks. The RPM headers and AppImage superblocks of the latest releases of the twelve `*craft` apps in § 5.2, `artcraft` and `craft-launcher` agree: every RPM is gzip (level 9; `artcraft` level 6) and every AppImage uses zstd. Older releases were not surveyed.
- AppImage runtime, same check: every one of those AppImages (x86_64 and aarch64) is type 2 with a squashfs image. None uses DwarFS.
- Prefer pure-Rust decoders, such as `ruzstd` and `lzma-rust2`, so the build needs no C toolchain. If a crate forces C, M1 says so. The host has `cc`, so this only blocks a musl build.

Crates checked on crates.io on 2026-11-27: `goblin` 0.10.7, `object` 0.41.0, `rpm` 0.30.2, `backhand` 0.25.5, `tar` 0.4.46, `ar` 0.9.0 (last released 2021), `clap` 4.6.10.

### 3.3 dlopen detection

Grepping bytes gave false positives in the lab. The string `XRandR` inside `geometryXRandR` was taken for a library (`2026-11-18-soname-prs-loaded-libs`). The strategy has layers, and each layer has a unit test:

0. **dlopen ELF notes.** Read any `.note.dlopen` notes first ([UAPI.12](https://uapi-group.org/specifications/specs/elf_dlopen_metadata/), owner `FDO`). A note's required sonames are treated like `DT_NEEDED`. Its recommended and suggested sonames are checked against Recommends/Suggests. A binary with notes still runs the layers below for sonames the notes don't list. Emitters already exist: [systemd/package-notes](https://github.com/systemd/package-notes) and the Rust crate [mahkoh/dlopen-note](https://github.com/mahkoh/dlopen-note).
1. **Gate.** Scan a binary only if it imports `dlopen`. Without it, it gets no SL104.
2. **Sections.** Scan `.rodata` and `.data.rel.ro` only. Never scan `.dynstr`, `.symtab` or `.strtab`, which hold symbol names.
3. **Shape.** Match `lib<name>.so<.N...>`. There is no left boundary. Rust literals are not NUL-terminated and sit back to back, so requiring one missed six sonames in GridCraft 0.19.1 (`valuelibEGL.so.1`, `gnulibXi.so.6libX11-xcb.so.1`). For the same reason a right boundary is required: a version ends the name, and an unversioned name must not run on into a word. Where the matched text holds a second `lib` followed by a letter, the name starts there (`libloadinglibEGL.so.1`), unless it follows `-`, `_` or `+` or is the `glib` of a word (`libglibmm`).
4. **Unversioned names.** Drop `libfoo.so` when `libfoo.so.N` is also present. If only the unversioned name is found, report it as info.
5. **Already needed.** Drop sonames in any `DT_NEEDED` of the package.
6. **Coverage through dependencies.** A soname counts as covered when a package that a hard requirement brings in depends on it, directly or further down. For example, a package that requires `libX11-xcb1` gets `libxcb.so.1` with it. Dependency trees are followed only from hard requirements (Requires, Pre-Depends and Depends) that are not part of an alternative. A Recommends or Suggests entry, or a branch of an alternative (`or` in rpm, `|` in deb), covers only what it provides itself: it may not be installed, and then neither is what it depends on. This uses the distro tables.
7. **Driver libraries.** `libcuda.so.1`, `libnvcuvid.so.1`, `libnvidia-encode.so.1` and Vulkan ICDs are reported as info, never as warnings. They come from the driver, not from a package.

The default is a warning, not an error. Only the X11 pair is proven fatal at runtime, and only for GridCraft. A per-project `shiplint.toml` can raise the level or waive one soname. Every waiver must give a reason.

### 3.4 Distro tables

These are generated, never typed by hand. `cargo xtask data` reads public repo metadata and writes one `data/distros/<id>.toml` per distro. Each file records the metadata revision and the date it was generated, and is left alone when only the date would change. The format is documented in `crates/shiplint/src/tables.rs`. The tables are built into the tool, so `check` needs none of them on disk. `--tables <DIR>` uses the tables in a directory instead.

| Need | RPM distros | deb distros |
|---|---|---|
| glibc version nodes | `provides` of the packages built from the glibc source, in `primary.xml` | version definitions of the libraries in the libc6 package |
| soname or name to package | `provides` in `primary.xml` | `Contents-<arch>.gz`, `Packages` |
| deps of a package | `requires` in `primary.xml` | `Packages` |
| base dirs + modes | the header of the `filesystem` package, fetched by the location and checksum in `primary.xml` | not needed |

- The tables are limited to a watch list, `data/watch.toml`: the sonames the corpus needs or loads, other common desktop sonames, and the package names whose dependencies are followed. `cargo xtask sonames <packages>` lists what a set of packages asks for. A full Contents index is 12–47 MB compressed ([trixie](https://deb.debian.org/debian/dists/trixie/main/Contents-amd64.gz), [jammy](http://archive.ubuntu.com/ubuntu/dists/jammy/Contents-amd64.gz)).
- The node **set** matters, not just the version number. Rocky 9's glibc `2.34-290.el9_9` provides `libc.so.6(GLIBC_2.35)(64bit)` and no libm node above 2.34 ([primary.xml](https://dl.rockylinux.org/pub/rocky/9/BaseOS/x86_64/os/repodata/repomd.xml)).
- Checked mapping, Leap 16.0 x86_64: `libxkbcommon-x11.so.0` maps to `libxkbcommon-x11-0`, `libX11-xcb.so.1` to `libX11-xcb1`, `libEGL.so.1` to `libglvnd`, and `libasound.so.2` to `libasound2`.
- Each rpm table lists every directory its `filesystem` package owns, under `[dirs.<arch>]`; the watch list does not limit these. On Fedora and Rocky that is about 17,000 per architecture, most of them under `/usr/share/locale` and `/usr/share/man`.
- Only the repositories of a default install are read. Rocky's CRB and EPEL are not.
- Alternatives, rich and weak dependencies are left out.
- A dependency that several packages satisfy is recorded as the distro's standard one, chosen by name alone: first the library package name of the required soname (`libz1` for `libz.so.1`, over `libz-ng-compat1`), then the provider whose name all the others extend with `-` (`libgcc_s1` over `libgcc_s1-gcc13`, `libcurl` over `libcurl-minimal`). Where neither names one, the dependency is left out, and `cargo xtask data` prints how many such cases each architecture has: one per package and set of providers.
- Fedora and Rocky build curl's library twice, as `libcurl` and `libcurl-minimal`, and either one satisfies a requirement on it. The standard name still stands for the library, but both packages are credited only with what both of them bring in, directly or further down, so nothing is hidden whichever is installed. A requirement that only the full build satisfies, such as `libcurl-full`, gets the same shorter list. This pair is listed by name in the generator (`xtask/src/table.rs`). The other sets of providers that the naming rules above choose between, which are mostly on openSUSE, are not compared this way.
- Downloads go to `~/.cache/shiplint-data`. Each index and package is checked against the checksum in `repomd.xml` or `Release`. Repository signatures are not verified; HTTPS to the distro's own host is what is trusted.
- Architectures: x86_64 and aarch64 everywhere. riscv64 for Rocky 10, Tumbleweed, Debian 13 and Ubuntu; the other targets publish no riscv64 repository where these are read from.
- `scripts/update-tables.sh` runs the generator again and commits any change once the tests pass. It is run by hand before a release; no CI job runs it, since the public repository is a mirror and a commit made there would be overwritten. A new repository revision counts as a change, even where no entry moved. Each output prints the table date.

Default target distros, with glibc versions checked on 2026-11-27:

| Distro | glibc | Source |
|---|---|---|
| RHEL/Rocky 8 | 2.28 | [Rocky 8 BaseOS](https://dl.rockylinux.org/pub/rocky/8/BaseOS/x86_64/os/Packages/g/) |
| RHEL/Rocky 9 | 2.34 * | [Rocky 9 BaseOS](https://dl.rockylinux.org/pub/rocky/9/BaseOS/x86_64/os/Packages/g/) |
| RHEL/Rocky 10 | 2.39 | [Rocky 10 BaseOS](https://dl.rockylinux.org/pub/rocky/10/BaseOS/x86_64/os/Packages/g/) |
| Leap 15.6 | 2.38 | [Leap 15.6 oss](https://download.opensuse.org/distribution/leap/15.6/repo/oss/x86_64/) |
| Leap 16.0 | 2.40 | [Leap 16.0 oss](https://download.opensuse.org/distribution/leap/16.0/repo/oss/x86_64/) |
| Tumbleweed | rolling | regenerated before a release |
| Fedora 43 | 2.42 | [Bodhi](https://bodhi.fedoraproject.org/updates/?packages=glibc) |
| Fedora 44 | 2.43 | Bodhi, as above |
| Debian 12 | 2.36 | [packages.debian.org](https://packages.debian.org/bookworm/libc6) |
| Debian 13 | 2.41 | [packages.debian.org](https://packages.debian.org/trixie/libc6) |
| Ubuntu 22.04 | 2.35 | [Launchpad](https://launchpad.net/ubuntu/+source/glibc) |
| Ubuntu 24.04 | 2.39 | Launchpad, as above |
| Ubuntu 26.04 | 2.43 | Launchpad, as above |

\* plus backported libc-only nodes, as above.

- **(unverified)** Leap 15.6's end-of-life date. The openSUSE Lifetime wiki page refused the scripted fetch (HTTP 403). Its repo was still served on 2026-11-27.

### 3.5 Output

- **Text:** one line per finding, `CODE slug path: message`, grouped by artifact, then a count.
- **JSON** (`--format json`): `schema_version`, `tool`, and an `artifacts` list. Each artifact has `path`, `sha256`, `format`, `arch`, `tables` (id and date) and `findings`.
- Each finding has `code`, `slug`, `severity`, `subject` (soname, directory or file), `message`, `targets` (distro ids) and `evidence` (for example, the symbols behind a glibc node).
- Codes are never renumbered or reused. A code retired after a release, or dropped before the first one (§ 2), stays listed in `docs/CHECKS.md`.

### 3.6 Exit codes

| Code | Meaning |
|---|---|
| 0 | no finding at or above `--fail-on` (default `error`) |
| 1 | at least one such finding |
| 2 | usage error, or an artifact could not be read |

## 4. Language

Recommendation: **Rust.**

| Factor | Rust | Python |
|---|---|---|
| Upstream reads it | yes, all the apps | less so |
| Ship as an Action | one static binary | interpreter + pip |
| ELF | `goblin`, `object` | `pyelftools` 0.33, `lief` |
| RPM | `rpm` 0.30.2, pure Rust | `rpmfile` 2.2.1 |
| squashfs | `backhand` 0.25.5 | `PySquashfsImage` 0.9.0 (2023) |
| Agent loop | cargo build + test | no build step |

- **Action egress.** craft-common-actions' `packaging-lint.yml` runs `harden-runner` with `egress-policy: block`. The allow list has GitHub release assets and Ubuntu mirrors, but no `pypi.org`. A released binary fits it with no change; a `pip install` would not ([packaging-lint.yml](https://github.com/storytold/craft-common-actions/blob/main/.github/workflows/packaging-lint.yml)).
- **Precedent.** The same file downloads actionlint as a binary and checks it with sha256. That is the pattern a v0.2 Action would use.
- **Build speed.** The host has cargo 1.99.0. A crate of this size builds in under a minute cold **(unverified; M0 measures it)**. Python's edge here is small.
- **Python's real advantage** is prototyping speed with pyelftools. The lab scripts are bash, `objdump` and `readelf`, so nothing is lost by not using Python.

## 5. Replay test corpus

The corpus is a list of artifacts with **expected findings**, not just pass or fail. `cargo xtask replay` runs the tool on each one and compares the result per code and subject.

- **Mismatch:** a finding that was expected and is absent, or one that is present and not expected.
- **Unsettled:** a finding the evidence does not decide yet. It is counted and listed apart, and never counted as a pass.
- **Unasserted:** a finding in a check family that has no row for that artifact. It is listed, and counted apart from mismatches.
- Expectations come from the results dirs. They are never edited to match tool output. A new finding that looks real is reported to the owner, the same way a failing test would be.

### 5.1 Fetching and pinning

- **Releases.** Fetch from `github.com/storytold/<app>/releases` into `~/.cache/shiplint-corpus/`. Check each file against the release's `SHA256SUMS.txt`. Then check it against the sha256 pinned in `corpus/corpus.toml`, written on first fetch. Artifacts are never committed. Spot-checked on 2026-11-27: all the corpus releases below still serve their files.
- **PR builds.** These are rebuilt the way the lab built them: the release's files unpacked as the staging dir, and nfpm 2.47.0 (sha-pinned) run in a container with the PR's `nfpm.yaml` at a pinned commit. `nfpm.yaml` and `postinst.sh` are read from upstream's repository by commit and pinned by sha256. nfpm output is not byte-stable, so the inputs are pinned, not the output.
- **Portability.** `cargo xtask portable` runs the static musl binary in `ubuntu:22.04` and `fedora:44` with no network, over every release and repack of the corpus file, and compares its JSON byte for byte with the host build's. Each run must take under 10 s.
- **Disk.** Each RPM is about 66 MB, so the full set is roughly 2–3 GB **(estimate)**.

### 5.2 Expected findings

Rel = release. Repack = release files packaged with that commit's `nfpm.yaml`. Arch is x86_64 unless stated.

**SL103: DT_NEEDED**

| Artifact | Expect | Source dir |
|---|---|---|
| Rel vectorcraft 0.9.0 rpm | SL103 `libc.so.6`, `libm.so.6`, `libgcc_s.so.1` | 10-11-vectorcraft-1275 |
| Repack vectorcraft 0.9.0 @ `11f9fa1d` | none | 10-11-vectorcraft-1290 |
| The five `11-13` repacks | none | 11-13-install |

**SL104/SL105: dlopen**

| Artifact | Expect | Source dir |
|---|---|---|
| The five `11-13` repacks above | SL104 `libxkbcommon-x11.so.0`, `libX11-xcb.so.1`, `libwayland-egl.so.1`; SL105 `libXrandr.so.2` | 11-18-loaded-libs, 11-18-x11-start |
| Repack @ gridcraft `b1099a74`, deckcraft `f41ae047`, cadcraft `74f87490`, soundcraft `949dba0f`, filmcraft `46a8d48e` | none of those | 11-18-loaded-libs |
| Rel photocraft 0.23.1 rpm | no SL104 for the X11 pair | 11-18-photocraft-5686-rocky9 |
| Any of the above | never `libXrandr` from SL104 | 11-18-loaded-libs |
| FilmCraft builds | NVIDIA libs as info only | 11-18-loaded-libs |

Unsettled: `libdbus-1.so.3` (named by all five GUIs and declared by none), and `libva.so.2` / `libva-drm.so.2` in FilmCraft.

`libxcb.so.1`:

- **Expected, as an SL104 warning,** on the GridCraft, DeckCraft, CadCraft and SoundCraft repacks above, at both commits of each (eight artifacts). Their binaries name it and no requirement or recommendation of theirs is on it. At the first commit of each, `libX11-xcb.so.1` is not declared, and at the second it is only recommended. Rule 6 (§ 3.3) follows dependencies from hard requirements only, so neither brings `libxcb.so.1` in. The install evidence, from 2026-11-27: each of the eight was installed with zypper in `opensuse/tumbleweed` (`sha256:841a591f90d9`), keeping the image's `solver.onlyRequires = true`. All eight installs exited 0, and `libxcb1` was not installed.
- **Not expected** on the two FilmCraft repacks and on PhotoCraft 0.23.1.

**SL2xx: glibc floor**

| Artifact | Expect | Source dir |
|---|---|---|
| Rel photocraft 0.23.1 rpm | SL201 (libm 2.35) | 11-18-photocraft-5686-rocky9 |
| Rel photocraft 0.8.2, lightcraft 0.7.1 rpm | SL201 | 10-14-opensuse-rpm |
| Rel vectorcraft 0.9.0 rpm | SL201 | 10-11-vectorcraft-1275 |
| Rel vectorcraft 0.10.0 rpm | SL203 | 10-14-opensuse-rpm |
| Rel riscv64 deb: filmcraft 0.10.0, gridcraft 0.9.0, soundcraft 0.10.0, artcraft-launcher 0.6.1 | SL202 (2.35 < 2.39) | 10-21-riscv64-glibc-floor |
| Rel filmcraft 0.7.2 rpm (`glibc >= 2.35`) | none | 10-14-opensuse-rpm |
| Repack photocraft 0.23.1 @ `58ed6f70` (#5686) | none | 11-21-photocraft-5686-main-merge |
| The five `11-13` repacks | none | 11-13-install |
| Rel x86_64 deb of the riscv64 rows | none | 10-21-riscv64-glibc-floor |

**SL301: base directories**

| Artifact | Expect | Source dir |
|---|---|---|
| The nine 10-14 rel rpms | SL301 ×2 (mime, mime/packages) | 10-14-opensuse-rpm |
| Rel gridcraft 0.19.1, deckcraft 0.18.1, cadcraft/soundcraft/filmcraft 0.20.1 rpm | SL301 ×2 | 11-13-install |
| The five `11-13` repacks | none | 11-06-mime-dirs, 11-13-install |
| Rel wordcraft with `5f87d746` (#5369) | none | 11-06-mime-dirs |
| Any deb | SL301 never runs | n/a |

- The first WordCraft release with #5369 is v0.16.0 (2026-11-06). v0.15.2 (2026-11-05) does not contain `5f87d746`: GitHub's compare of the commit with that tag says they diverged, with the tag 190 commits behind, and for v0.16.0 says the tag is ahead with nothing behind (checked 2026-11-27).

### 5.3 Fixtures

- `fixtures/elf/`: small ELF files that each test one rule. Examples: a soname in `.dynstr` only, `XRandR` in `.rodata`, a binary without `dlopen`, and a weak versioned `GLIBC_2.39` reference. They are built by `fixtures/build.sh` in a pinned `debian:bookworm` image. The script and sha256s are committed, and the binaries are small enough to commit too.
- `fixtures/pkg/`: tiny `.rpm`, `.deb` and AppImage files built from those ELFs with nfpm 2.47.0, plus one RPM that owns `/usr/share/mime`.
- `fixtures/rules/`: the ELF files and the two packages for the checks of M2, built by `fixtures/build-rules.sh` from `fixtures/src/rules/`.
- `fixtures/tables/`: frozen distro tables, so unit tests never use the network. They are hand-made test data, not snapshots of a distribution.

## 6. Milestones

Each milestone ends with one commit. Builds run with `nice 19` and one at a time.

**M0: skeleton.** A workspace, a clap CLI, and the finding and JSON types.
- Done: `cargo fmt --check`, `cargo clippy -- -D warnings` and `cargo test` are green.
- Done: `shiplint check /nonexistent` exits 2.
- Done: cold build time is written to the commit message.

**M1: unpack.** RPM, deb and AppImage into the model, with `shiplint inspect --format json`.
- Done: the fixtures match golden JSON.
- Done: for gridcraft 0.19.1 x86_64 rpm, deb and AppImage, the file list and relations equal a reference script's output, with 0 diffs. The script uses `rpm -qp`, or `ar` and `tar` in a `debian:trixie` container.
- Done: compression and AppImage runtime are recorded (§ 3.2).

**M2: ELF checks and tables.** SL103–SL105, SL2xx, and `cargo xtask data` for the § 3.4 distros.
- Done: each § 3.3 rule has a passing fixture test.
- Done: `cargo xtask replay --only SL103,SL104,SL105,SL2` gives 0 mismatches.
- Done: the unsettled list is printed.
- Done: a Rocky 9 table built from live metadata has the libc 2.35 node and no libm 2.35 node.

**M3: SL301 and the full replay.** SL301 and the `filesystem` data it needs. SL101, SL102 and SL401 are dropped (§ 2).
- Done: `cargo xtask replay` gives 0 mismatches over all of § 5.2.
- Done: the unverified rows in § 5.2 are filled from evidence, or marked unavailable.

**M4: release-ready.** A static musl binary, `docs/CHECKS.md` (one section per code, and the dropped numbers), a README and a changelog.
- Done: the musl binary, run in `ubuntu:22.04` and `fedora:44` with nothing installed, gives JSON identical to the host's on the whole corpus.
- Done: each artifact takes under 10 s.
- Done: the weekly table job runs once by hand and commits nothing when nothing changed.

After M4 the owner decides on § 7.5. v0.2 starts with the Action.

## 7. Calls for the owner

**Decided 2026-11-27:**
- Name: keep `shiplint`. Sharing a name with an unrelated project is fine.
- Language: Rust.
- Licence: `MIT OR Apache-2.0`.
- Go public after M3.
- v0.1 is SL103–SL105, SL2xx and SL301. SL101, SL102 and SL401 are dropped (§ 2).
- Before M0 there is one more condition: a GitHub search for a similar open-source project. If one exists, use it or contribute to it instead of building this.

**7.1 Name.** Checked on 2026-11-27: crates.io, PyPI, npm, and GitHub repo search.

| Name | Collisions |
|---|---|
| shiplint | npm `shiplint` 1.6.0: iOS App Store pre-submission linter. GitHub: `ShipLint` (TypeScript), a 0★ repo. crates.io and PyPI are free. |
| pkgfloor | none found |
| sonalint | registries free. Reads like SonarLint, and upstream already runs SonarCloud. |
| distrolint | registries free. GitHub: a Raku "App-DistroLint" (0★), which lints Raku distributions. |

- A. **Rename to `pkgfloor`** (recommended). It is clean everywhere, and "floor" is what three of the checks measure.
- B. Keep `shiplint`. crates.io is free, but search results show another "pre-ship linter".
- C. `distrolint`.

**7.2 Language.**
- A. **Rust** (recommended, § 4).
- B. Python.

**7.3 License.**
- A. **`MIT OR Apache-2.0`** (recommended). This is the Rust default, and it is compatible with the apps' Apache-2.0.
- B. Apache-2.0 only, to match upstream exactly.
- C. GPL-2.0-or-later. This is needed only to copy code from rpmlint or lintian, which are GPL. The plan reads them and copies nothing.

**7.4 When to go public.**
- A. **After M3** (recommended): the replay has 0 mismatches, so the first public claim is backed by evidence.
- B. Now, with this plan only.
- C. After upstream adopts it.

**7.5 Offer it to the craft maintainers.**

**Decided 2026-11-29: C for now.** No PR yet: upstream's release pipeline is changing fast and the five RPM soname PRs are unreviewed. Revisit A once they merge.
- A. **After M4, a PR to `craft-common-actions`** (recommended). It adds an opt-in step to `release.yml` after nfpm runs, and downloads the binary checked by sha256.
- B. Use `packaging-lint.yml`'s `extra-checks-script`. Not advised: that job lints sources before any package exists.
- C. Don't offer it. Run it on each release and file what it finds.

## 8. Risks

| Risk | Mitigation |
|---|---|
| dlopen rules miss or invent libraries | layered rules (§ 3.3), warning by default, the unsettled list |
| Only GridCraft proven at runtime | B2 claims only what was run; trace mode in v0.2 |
| Upstream fixes every bug first | the corpus is historical and still tests the tool; its value to them drops |
| Upstream builds its own check | offer early (§ 7.5); it can be a step in theirs |
| Tables go stale | regeneration before each release; table date in every output |
| Mirrors or the wiki refuse scripts | cache metadata by revision; record failures |
| Release files deleted | pinned sha256 and local cache; a missing row is marked, not dropped |
| GPL code copied by accident | study rpmlint and lintian behaviour only; a note in CONTRIBUTING |
| A crate needs C (zstd) | pure-Rust decoders first; M1 reports any C dependency |
| RAM and disk on the build host | one build or container at a time; about 5 GB of cache (2.4 GB metadata, 2.8 GB corpus) |
| The name collides | § 7.1 decided before going public |
| Coverage over-credits and hides a gap | accepted for now: an alternative counts what any branch provides, and a requirement with several providers credits all their trees (only the `libcurl` pair is narrowed) |
| On rpm, SL103 ignores what a version requirement brings | a package requiring only `libm.so.6(GLIBC_2.35)` still gets SL103 for `libc.so.6`, which glibc would supply |
| `cargo package` cannot see `data/distros/` | likely, not tried: the built-in tables are included from outside the crate directory; settle before publishing to crates.io |
| The built-in tables are large | `data/` is 7.8 MB, mostly the directories the Fedora and Rocky `filesystem` packages own (about 17,000 per architecture). Trimming them would lose SL301 findings. The stripped x86_64 musl binary is 10.6 MB with them built in (2026-11-27) |

### Prior art (studied, not copied)

| Tool | What it covers |
|---|---|
| [appimagelint](https://github.com/TheAssassin/appimagelint) (MIT) | AppImage only. Checks: `glibc_abi`, `glibcxx_abi`, desktop files through `desktop-file-validate`. Mounts the image. It is per-distro: it fetches and caches glibc versions for Debian, Ubuntu and Rocky. It compares version numbers only, not the set of nodes, so it would miss SL203. |
| [binport](https://github.com/Juanbanpar/binport) (Apache-2.0), [bincompat](https://github.com/alexander-src/bincompat) (MIT) | Rust. They check the glibc ceiling of one bare ELF against hand-typed distro presets (6 and 8). They read no packages and no declared deps. Both have 0★ (checked 2026-11-27). |
| [blint](https://github.com/owasp-dep-scan/blint) (MIT) `elf_dlopen.py` | dlopen heuristics on bare ELFs: a dlopen gate plus soname strings. It is MIT, so it may be copied with attribution, not only studied. |
| [rpminspect](https://github.com/rpminspect/rpminspect) `dsodeps` | Diffs DT_NEEDED between two builds of the same package. It does not check against declared requires. |
| namcap `sodepends` (GPL) | SL103/SL105 for Arch packages, against the host pacman db only. |
| [borg glibc_check.py](https://github.com/borgbackup/borg/blob/master/scripts/glibc_check.py) | the newest glibc symbol in a binary |
| [bitcoin symbol-check.py](https://github.com/bitcoin/bitcoin/blob/master/contrib/guix/symbol-check.py) (MIT) | glibc and lib allow list. It now lives in `contrib/guix/`, not `contrib/devtools/`. |
| [tugger-binary-analysis](https://crates.io/crates/tugger-binary-analysis) (MPL-2.0) | ELF and glibc analysis in Rust. 0.7.0, last released 2022-12-29. |
| [rpmlint](https://github.com/rpm-software-management/rpmlint) (GPL-2.0) | `explicit-lib-dependency`. It matches names that start with `lib` or end in `lib(s)`, so it misses `vulkan-loader`. It does not know the target distros. Its `standard-dir-owned-by-package` is the baseline for SL301, but its hard-coded `STANDARD_DIRS` lacks `/usr/share/mime`. SL301 differs by using each target distro's real `filesystem` list. Run with its default configuration on the corpus on 2026-11-27, it reported none of the dlopen, glibc-floor, base-dir or SL103 bugs. |
| lintian (GPL) | Debian only. Its source was not studied in detail. Run with its default configuration on the corpus on 2026-11-27, it reported none of the dlopen, glibc-floor, base-dir or SL103 bugs. |

The GitHub search on 2026-11-27 found no project that checks a built package's declared deps and glibc floor against its ELF needs, per distro. No maintained per-distro soname→package table was found either, so § 3.4's generator stays. The build-side generators all run on the build host and are not checkers. They are cargo-generate-rpm `--auto-req`, cargo-deb `$auto`, cargo-dist `linkage.rs`, and elfdeps.

**The audience is wider than the craft apps.** Other nfpm users have hit the same bug: [radar#2545](https://github.com/skyhook-io/radar/issues/2545), [devsy#1818](https://github.com/devsy-org/devsy/pull/1818), [cdj3k-emu#27](https://github.com/nsaintot/cdj3k-emu/pull/27). nfpm has no open issue asking for auto-requires.
