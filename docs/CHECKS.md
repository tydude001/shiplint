# Checks

One section per code. Codes are never renumbered or reused.

| Code | Slug | Default | Formats |
|---|---|---|---|
| [SL103](#sl103-needed-undeclared) | `needed-undeclared` | error | rpm, deb |
| [SL104](#sl104-dlopen-undeclared) | `dlopen-undeclared` | warning | rpm, deb |
| [SL105](#sl105-declared-unused) | `declared-unused` | info | rpm |
| [SL201](#sl201-glibc-floor-missing) | `glibc-floor-missing` | error | rpm, deb |
| [SL202](#sl202-glibc-floor-too-low) | `glibc-floor-too-low` | error | rpm, deb |
| [SL203](#sl203-glibc-floor-wrong-lib) | `glibc-floor-wrong-lib` | error | rpm, deb |
| [SL204](#sl204-glibc-target-unsupported) | `glibc-target-unsupported` | info | rpm, deb, AppImage |
| [SL301](#sl301-owns-base-dir) | `owns-base-dir` | error | rpm |

The [dropped numbers](#dropped-numbers) are listed at the end.

Findings that depend on the distro name the targets they apply to, from the
[distro tables](PLAN.md#34-distro-tables). An rpm is
checked against the rpm distros and a deb against the deb distros, at the package's architecture.
A library that the package ships itself, and the dynamic loader, are never reported by SL103 or
SL104.

## SL103 needed-undeclared

**Error.** Subject: a soname.

A binary lists the library in `DT_NEEDED`, so it cannot start without it, and no hard requirement
covers it. A required entry of a [dlopen note](https://uapi-group.org/specifications/specs/elf_dlopen_metadata/)
counts the same way.

- **rpm:** `Requires` and pre-requirements must name the soname capability, such as
  `libxkbcommon.so.0()(64bit)`, or a package that provides it on that distro. Dependencies of
  other requirements are not followed.
- **deb:** `Depends` or `Pre-Depends` must name the package that provides the library.

It is info, not an error, for a library that comes from a GPU driver, and on a deb when no table
says which package provides the library.

**Fix:** add the requirement. For an rpm, a soname capability works on every rpm distro; a package
name often does not.

## SL104 dlopen-undeclared

**Warning.** Subject: a soname.

A binary loads the library at runtime, and neither a requirement nor a recommendation covers it.
The package installs, and the program fails or loses a feature when it asks for the library.

The names come from dlopen notes, and from the read-only data (`.rodata`, `.data.rel.ro`) of a
binary that imports `dlopen`. The second is a heuristic: a name in a binary does not prove that it
is loaded, or that the program cannot do without it.

A library is covered when `Requires`, `Pre-Depends`, `Depends` or `Recommends` names it or a
package that provides it, or when a hard requirement outside any alternative brings that package in
through its own dependencies.

It is info for a library from a GPU driver, for a name with no version (`libfoo.so`), for a
suggested dlopen note, and on a deb when no table says which package provides the library.

**Fix:** recommend the library, or require it if the program cannot run without it. If the finding
is wrong or does not matter, waive it with a reason (below).

```toml
# shiplint.toml, passed with --config
[dlopen]
level = "error"          # optional: raise SL104 warnings to errors

[[waive]]
soname = "libdbus-1.so.3"
reason = "only used for the optional file dialog"
```

## SL105 declared-unused

**Info.** Subject: a soname. rpm only, because a deb declares packages, not sonames.

The package requires, recommends or suggests a soname that none of its binaries names. In an `or`
such as `(libvulkan.so.1()(64bit) or libEGL.so.1()(64bit))`, naming one branch is enough.

**Fix:** drop the declaration, unless something the tool does not read needs it, such as a script
or a plugin loaded by another library.

## SL201 glibc-floor-missing

**Error.** Subject: a glibc library.

The binaries need a `GLIBC_x.y` version node, and the package declares no numbered glibc floor. It
installs on a distro with an older glibc and then fails to start.

**Fix:** declare the floor. On rpm, `libc.so.6(GLIBC_2.34)(64bit)` or `glibc >= 2.34`; for a node of
another library, name that library, as in `libm.so.6(GLIBC_2.35)(64bit)`. On deb,
`libc6 (>= 2.35)`.

How SL201 to SL203 read a package:

- The evidence lists the symbols behind the version node.
- Weak version requirements and `GLIBC_PRIVATE` are ignored.
- A floor inside an alternative does not count.

## SL202 glibc-floor-too-low

**Error.** Subject: a glibc library.

A floor is declared, but its number is lower than the newest node the binaries need. This often
happens when one architecture needs a newer glibc than the others and all of them share a
hard-coded floor.

**Fix:** raise the floor, ideally computed from the built binaries for each architecture.

## SL203 glibc-floor-wrong-lib

**Error.** Subject: a glibc library.

The declared number is high enough, but it is on another library, and some target accepts the
package while lacking the node that is needed. For example, RHEL 9's glibc 2.34 backports
`GLIBC_2.35` in `libc` and not in `libm`: a package that requires `libc.so.6(GLIBC_2.35)(64bit)`
but needs the node from `libm` installs there and cannot start.

**Fix:** declare the node on the library that provides the symbols.

## SL204 glibc-target-unsupported

**Info.** Subject: the library of the newest missing node.

Lists the targets where the binaries cannot run, whatever the package declares. This may well be
intended. It is the only check run on an AppImage, which declares nothing.

**Fix:** none needed if those distros are not supported. Otherwise build against an older glibc.

## SL301 owns-base-dir

**Error.** Subject: a directory. rpm only.

The package owns a directory that a target distro's `filesystem` package owns. Where the modes
differ, `rpm -U` can refuse the install, or the system directory is left with the wrong mode. The
evidence gives both modes.

**Fix:** list the files the package installs, not the whole tree, so that it owns no shared
directory. In nfpm, that means one `contents` entry per file instead of a source directory.

## Dropped numbers

These were planned and dropped before the first release. They are not implemented, and their
numbers are never reused.

| Code | Slug | Why |
|---|---|---|
| SL101 | `package-name-require` | rpmlint's `explicit-lib-dependency` reports requirements by package name, though it misses some names |
| SL102 | `package-name-recommend` | as SL101, for recommendations |
| SL401 | `exec-needless-quotes` | `.desktop` entries are not checked |
