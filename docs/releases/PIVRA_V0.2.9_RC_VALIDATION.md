# Pivra v0.2.9 release candidate validation

This record tracks the v0.2.9 release candidate: the accepted evidence, the
remaining publication gates and the preparation-time automated checks. It is
updated as gates pass; unchecked rows are not verified.

Candidate source: `816d17f0a122996565b87148ac8264688b096596` plus the
uncommitted version bump (`Cargo.toml`, `Cargo.lock`, `packaging/arch/PKGBUILD`
to `0.2.9`, `pkgrel=1`) and the release documentation prepared with it.

## Preparation-time automated checks

Run 2026-12-25 in the preparation container against the candidate tree
(with the version bump applied). The container has no Xvfb display and no
writable Fontconfig cache; environment-dependent results are noted.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo check --locked` | PASS (exit 0) |
| `cargo clippy --locked --all-targets` | exit 0; 7 warnings in 4 groups (complex type ×2, too many arguments ×3, loop-index ×2), no errors. Recorded as pre-existing at `6516e75`; `-D warnings` would fail on them. |
| `cargo test --locked` (lib) | PASS: 189 passed, 0 failed |
| `cargo test --locked` (`--bin pivra`) | 83 passed, 1 failed, 1 ignored. The failing test name was not captured in the preparation log; environment lacked Xvfb and a writable Fontconfig cache. The full-suite record at `6516e75` was 309 passed / 0 failed under the dropped-caps Xvfb harness. Identification is deferred to the release validation task. |
| `cargo test --release --lib thumbnail` (scoped, at `816d17f`, before the bump) | PASS: 53/53 (thumbnail factory, probe and capability tests) |
| Python discovery suites | Not run during preparation |

### Thumbnail factory probe contract (verified at `816d17f`)

Exercised against the real compiled factory binary:

| Input | Observed result |
| --- | --- |
| `image/png` probe | `1`, exit 0 |
| `video/mp4` probe | `1`, exit 0 |
| `text/plain` probe | `0`, exit 0 |
| Bad guards | exit 2, empty stdout |
| Probe wall time | 0.00 s; no cache or scratch side effects |
| Generation protocol | Unchanged: `ineligible` exit 3, `failed:` exit 4, guards exit 2 |

## Stability gates S01–S17

From [V0.2.9 progress](../development/V0.2.9_PROGRESS.md):

| Gate | Status |
| --- | --- |
| S01 exit crash (GstPlay dispose race) | VERIFIED — upstream GStreamer 1.28.10 fix; native retest 4 checks, 8/8 clean terminations, zero warnings on 1.28.10-2 |
| S02 quantitative thumbnail traces | DISCONTINUED_BY_OWNER — synthetic benchmarking stopped; evaluate through normal usage |
| S03 GNOME filename collation | VERIFIED |
| S04–S05 | VERIFIED |
| S06 still-image budgets | VERIFIED — 24 MP editing limit kept, 64 MP viewing |
| S07 metadata-loss warning | VERIFIED |
| S08–S11 | VERIFIED |
| S12–S13 | PASS_ON_HARDENING_PENDING_GNOME |
| S14–S15 | DEFERRED |
| S16 wheel navigation / implicit seek | PASS_PENDING_PHYSICAL |
| S17 submenu behavior | PASS_PENDING_PHYSICAL |

## Native environment

- Physical GNOME acceptance at `47b5d6d`: 12 PASS / 1 FAIL (previous-media
  navigation on the stock GTK route). The failure was the S01 companion case
  and passed after the GStreamer 1.28.10 retest.
- Native retest on GStreamer 1.28.10-2, GTK 4.24.2-1, RX 7900 XT: PASS.
- Development package `pivra 0.2.9dev-1` built from `816d17f` on native Arch;
  its validation passed (owner-reported).
- Remaining native gates: folder events/aliases on GNOME with secure decode,
  physical wheel/touchpad checks, submenu behavior on the physical
  compositor. Playback evidence recorded before GStreamer 1.28.10 should be
  re-established during that pass.

## Release metadata

| Item | State |
| --- | --- |
| `Cargo.toml` / `Cargo.lock` | `0.2.9` (uncommitted bump) |
| `packaging/arch/PKGBUILD` | `pkgver=0.2.9`, `pkgrel=1`, `options=('!debug')` |
| Version display | `env!("CARGO_PKG_VERSION")` in `src/main.rs` follows the bump |
| `.SRCINFO`, `release-source.conf` | Local-only, ignored; not tracked |
| Package docs | PKGBUILD installs both v0.2.9 release notes and this validation record |

## Preflight

- `make release-preflight VERSION=0.2.9 --candidate`: the documentation and
  metadata checks pass; the tracked-tree check fails until the bump and this
  documentation are committed.
- Publication mode additionally requires the real staged binary
  (`--binary` or `--staging-root`); it is not prepared yet.

## Publication status

- [ ] Commit the version bump and release documentation on `dev`.
- [ ] Resolve the one failing `--bin pivra` test in the release validation
      task (environment identification first).
- [ ] Native Arch package build and acceptance for `0.2.9-1`.
- [ ] Remaining physical gates (S12/S13/S16/S17) and GStreamer 1.28.10
      playback re-establishment.
- [ ] Tag `v0.2.9`, AUR publication.

The candidate is **not published**: no tag exists, AUR still serves
`0.2.8-1`, and the stable GitHub release is pending.
## Native Arch candidate acceptance — 2026-12-25

- Candidate commit: `8ac8037`.
- Native Arch clean package build: PASS.
- ELF, version, helper, LGPL, modified sources and 184 locked crate sources: PASS.
- Package: `pivra-0.2.9-1-x86_64.pkg.tar.zst`.
- Package SHA-256: `f248cb0a1bb402599f8023524c8cf495fe4e00d047fa180325cc1932ca22db42`.
- Installation confirmed by the owner.
- Native GUI acceptance was not separately recorded in this step.
