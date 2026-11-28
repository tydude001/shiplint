# Changelog

## 0.1.0 (unreleased)

First version.

- `shiplint check` for `.rpm`, `.deb` and AppImage files, with text and JSON output.
- Checks: SL103 `needed-undeclared`, SL104 `dlopen-undeclared`, SL105 `declared-unused`,
  SL201 `glibc-floor-missing`, SL202 `glibc-floor-too-low`, SL203 `glibc-floor-wrong-lib`,
  SL204 `glibc-target-unsupported`, SL301 `owns-base-dir`.
- Built-in tables for thirteen distros.
- `shiplint inspect` prints the unpacked model.
- `shiplint.toml` raises the SL104 level or waives a soname, with a reason.
