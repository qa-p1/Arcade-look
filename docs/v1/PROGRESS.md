# Arcade Look v1 progress

Detail for `qa-p1/Arcade-catalog` > `dev/v1/PROGRESS.md`. Newest first.

## 2026-11-29 (cloud session) - 1.1.2 released

[#49](https://github.com/qa-p1/Arcade-look/pull/49) (Rust 1.92), [#50](https://github.com/qa-p1/Arcade-look/pull/50)
(Tauri 2.12, notify-rust 4.19, zip 9.9, notices regenerated) and [#51](https://github.com/qa-p1/Arcade-look/pull/51)
(version 1.1.2) merged; 7850020 was tagged `v1.1.2-rc.1`. Its [Release](https://github.com/qa-p1/Arcade-look/actions/runs/46265253598)
passed. [Gates](https://github.com/qa-p1/Arcade-look/actions/runs/46268528119) passed 12/12 on its published files
(previous: 1.1.1), and [Promote](https://github.com/qa-p1/Arcade-look/actions/runs/46269281836) made it
[1.1.2](https://github.com/qa-p1/Arcade-look/releases/tag/v1.1.2). The AppImage, dmg, setup.exe and SHA256SUMS have the
same SHA-256 digests as rc.1.

## 2026-11-28 (cloud session) - 1.1.1 released

[#47](https://github.com/qa-p1/Arcade-look/pull/47) (Restart Files for a GNOME Files that predates the setup, a shorter
setup summary) merged as d813a5d and was tagged `v1.1.1-rc.1`; its [Release](https://github.com/qa-p1/Arcade-look/actions/runs/46173958445)
passed. [Gates](https://github.com/qa-p1/Arcade-look/actions/runs/46175533428) passed 12/12 on its published files
(previous: 1.1.0), and [Promote](https://github.com/qa-p1/Arcade-look/actions/runs/46176315996) made it
[1.1.1](https://github.com/qa-p1/Arcade-look/releases/tag/v1.1.1). The AppImage, dmg, setup.exe and SHA256SUMS have the
same SHA-256 digests as rc.1; `manifest.json` and `arcade-release.json` differ only in the channel, the tag and the
notes link, and `manifest.json.sig` is new.

## 2026-11-23 (cloud session) - 1.1.0 released

[#45](https://github.com/qa-p1/Arcade-look/pull/45) (Arcade Link 1.1.1 offers in the Actions menu, Link 1.1 file kinds
and card fields) merged as e9518e6 and was tagged `v1.1.0-rc.1`. [Gates](https://github.com/qa-p1/Arcade-look/actions/runs/45180237137)
passed 12/12 on its published files (previous: 1.0.0), and [Promote](https://github.com/qa-p1/Arcade-look/actions/runs/45182488147)
made it [1.1.0](https://github.com/qa-p1/Arcade-look/releases/tag/v1.1.0). The AppImage, dmg, setup.exe and SHA256SUMS
have the same SHA-256 digests as rc.1; `manifest.json` and `arcade-release.json` differ only in the channel, the tag and
the notes link, and `manifest.json.sig` is new. Dependabot #26-#29, #34 and #35 were folded into #45; #32 (zbus 6, a
second zbus beside 5) and #33 (lofty 0.25, needs Rust 1.89) were closed with the reason.

## 2026-11-17 (cloud session) - 1.0.0 promoted

`v1.0.0-rc.3` (b25664e, Link 1.0.13) passed [Gates](https://github.com/qa-p1/Arcade-look/actions/runs/44048439660)
12/12 on its published files, and [Promote](https://github.com/qa-p1/Arcade-look/actions/runs/44068848634) made it
[1.0.0](https://github.com/qa-p1/Arcade-look/releases/tag/v1.0.0), now the latest release. The AppImage, dmg, setup.exe
and SHA256SUMS have the same SHA-256 digests as rc.3. `manifest.json` and `arcade-release.json` differ only in the
channel (`test` to `stable`) and the tag, and `manifest.json.sig` is new. rc.2's Restart hang in Gates was Link's
(D22): the unpacked copy inherited the launcher's FUSE-mount environment, fixed in Link 1.0.13.

## 2026-11-16 (cloud session) - Link conformance before rc.2

D21: `arcade-link conformance .` failed 5 checks on rc.1 (ID-1, ID-2, ID-3, REPO-1, REL-1); it now shows 0 failed. Added
the desktop entry and both icons under `packaging/linux/` and shipped them in the AppImage, moved `CHANGELOG.md` to Keep a
Changelog 1.1.0, and gave the network steps in `ci.yml` and `build.yml` timeouts. No cargo, npm or tauri build was run.

## 2026-11-16 (cloud session) - Round 5: clean uninstall; 1.0.0

D20: the AppImage check compares the profile before install with what a plain uninstall and an uninstall with
`--remove-data` leave behind (Box's check), and its user-data sentinel now sits in Look's real settings folder. Version
1.0.0 for `v1.0.0-rc.1`. The check runs only in CI (it needs the built AppImage).

## 2026-11-16 (cloud session) - Round 5: schema versions, migrations and safe downgrade

D19: `settings.json`, `state.json`, `window-geometry.json` and `install-dismissed.json` get the FS-2 treatment: a `schema`
(absent = 1, written only above 1, so 0.4.x still reads a v1 file as before), unknown fields kept through a save, a
newer file read but never written ("made by a newer Arcade Look"), and a file that can't be parsed moved to
`<name>.unreadable-<seconds>` instead of being replaced. 0.4.3 fixtures in `src-tauri/tests/data/v0.4.3/`; the
`upgrade()` migration is tested from them. Rust only: no npm or browser checks were run.

## 2026-11-16 (cloud session) - Round 5: accessibility pass

D17: `scripts/ui-checks/a11y.mjs` (`npm run test:a11y`, in `scripts/check`) runs axe-core 4.14.0's WCAG 2.1 A/AA rules on
every viewer with Info closed and open, the shortcuts overlay and every Settings section, in light and dark, and checks
a visible focus indicator on every Tab stop and no motion over 10 ms with reduced motion. On the sources it found 12
problems (4 causes), all fixed: toolbar buttons with visible text (the image viewer's "1:1") and the shortcut recorder
now have names that start with their visible text, the PDF page area is a focusable named region, and links in rendered
documents are underlined. Look's dialogs (the shortcuts overlay, messages) are modal: focus starts on their first
control, Tab stays inside and focus returns when they close (a `behaviour.mjs` test that failed before). Not covered:
3D models, HTML, Office documents, notebooks, slides, plugin output.

Tested locally (frontend only; no Rust built or run, `scripts/check` as a whole not run):
- `npm run format:check`, `npm run typecheck`, `npm run build`: pass.
- `scripts/ui-checks/check.mjs`, `behaviour.mjs`, `sanitize.mjs`, `a11y.mjs` through Link's `tools/e2e.py run --`
  (PLAYWRIGHT_CHROMIUM set to the installed Chromium): pass.

## 2026-11-15 (cloud session) - Round 5: security, licences and notices

D16: `SECURITY.md` (every row checked against the code, each with a test that exists or "not covered by a test"),
`deny.toml` and CI's `deny` job, `THIRD_PARTY_NOTICES.md` generated by `scripts/notices.py` and shipped in every
package (Settings → About opens it), `scripts/native-notices.py` for the AppImage's Ubuntu libraries (checked in
`build.yml` on the 22.04 runner), `.github/dependabot.yml` as Box's. Fixed instead of accepted: calamine 0.38, zip 9
(code change in `archive.rs`), pulldown-cmark 0.13.6, ruzstd 0.9.1, tokio 1.54, rustix 1.1.6, async-executor 1.14.1.
Twelve advisories are accepted with reasons (none a known vulnerability Look can reach). `npm audit --omit=dev`: none.
New tests: the window's CSP and permissions, the plugin asset route, which links open, the sanitiser and the HTML frame.
Known and documented: a document's `https` images are fetched. **The committed native-library list was not produced on
22.04**: it comes from the published 0.4.3 AppImage and the jammy archive index, so the first CI run of `build.yml` is
expected to fail that step once and print the corrected `packages.json` (the folder is uploaded as `native-notices`).

Tested locally (Rust 1.88.0, shared target dir):
- `cargo fmt --manifest-path src-tauri/Cargo.toml --check`, `cargo +1.88.0 clippy --manifest-path src-tauri/Cargo.toml
  --all-targets --locked -- -D warnings`: pass.
- `python3 scripts/isolate.py cargo test --manifest-path src-tauri/Cargo.toml --locked`: 94 unit tests and the 4 of
  `security_config` pass (91 before; the 9 link_consumer and 1 real_shelf tests stay `--ignored`).
- `cargo deny --manifest-path src-tauri/Cargo.toml --workspace --all-features check` (advisory database copied from
  RustSec at 2026-11-15, `--disable-fetch`): advisories, bans, licences, sources ok, no warnings.
- `python3 scripts/notices.py --check`, `check-docs.py`, `check-vendored.py`, `check-version.py`, `check-design.py`,
  `python3 -m unittest discover -s scripts -p 'test_*.py'` (12 tests), `npm run format:check`, `npm run typecheck`: pass.
- `scripts/ui-checks/sanitize.mjs`, `behaviour.mjs`, `check.mjs` (PLAYWRIGHT_CHROMIUM set, run directly): pass.
- `scripts/native-notices.py` against a small fake image on this 24.04 machine: writes, `--check` passes, a stale
  record fails and prints the corrected `packages.json`, an unowned library fails. Not run: against a real 22.04 build.

## 2026-11-15 (cloud session) - Link 1.0.11

- D14: Link 1.0.7 → 1.0.11 (crate, workflows, Link checkouts, design kit record). The first-run prompt, the trimmer
  preload and the stale-copy cleanup ask `runtime::is_unpacked_copy()`, so a marker inherited from another copy no
  longer counts.
- D15: Tier 1 on headless Hyprland (`tests/desktop/look_desktop.py`) in CI and in the gates. Written for the harness,
  which runs only in CI; its first run is this PR's.

## 2026-11-15 (cloud session) - step 7: release gates

D13: `gates.yml` on Link `app-gates.yml@v1.0.9` for the published rc, and `scripts/verify-upgrade.py`, the upgrade
gate Look did not have (CI runs it from the published 0.4.3).

Tested locally: `scripts/verify-upgrade.py` in Link's isolated runner (`tools/e2e.py run`) on the real published
AppImages, 0.4.1 → 0.4.3: passed. The workflow files parse.

## 2026-11-15 (cloud session) - step 5

Memory (D12), on `local/look-step5`, from `AUDIT/memory.md` and Box's D14: U1 (the resident runs from
`<data>/arcade/runtime/look-*`), W1 (3 s after the last window, WebKit's network process ends), W3b (page-out of the
idle heap, hidden only), W0 (release 15 s after start), OPEN1 (self-trim while a window is open, and
`libarcade-trim.so` for WebKit's helpers, vendored from Link v1.0.7). The arena cap and LK1 were already in (D8, D7).
Also from U1: uninstall removes Look's unpacked copies and the resident removes older versions' copies. Not taken, with
reasons, in D12: trim after each hide, OPEN2, OPEN3. `verify-appimage.py` and `verify-resident.py` now follow the
resident (the launcher exits 0), check it runs from the copy with the trimmer loaded in WebKit's helpers, and that the network
process is gone after each close.

Tested locally:
- `npm ci`, `npm run format:check`, `npm run typecheck`, `npm run build`: pass.
- `python3 scripts/check-version.py`, `check-docs.py`, `check-vendored.py` (56 files, the two trimmer sources
  included), `check-design.py`: pass. `python3 -m unittest discover -s scripts -p 'test_*.py'`: 12 tests OK.
- `cargo +1.88.0 fmt --all --check`: pass.
- `cargo +1.88.0 clippy --all-targets --locked -- -D warnings`: pass; with `--target x86_64-pc-windows-gnu`: pass.
- `python3 scripts/isolate.py cargo +1.88.0 test --manifest-path src-tauri/Cargo.toml --locked`: 91 passed (88 +
  `memory::tests` x3; the installer test now also covers the unpacked copies).
- `node scripts/ui-checks/check.mjs` and `behaviour.mjs` (PLAYWRIGHT_CHROMIUM set, run directly): PASS.
- `scripts/prepare-trimmer.py` builds `libarcade-trim.so`; preloaded into a copy of `sleep` named `WebKitWebProcess`
  it starts its trim thread.
- `py_compile` of the three scripts changed or added.
- Not run here (needs an AppImage, a bundle build or more disk than this machine has): `verify-appimage.py`,
  `verify-resident.py`, `check-native.py`, the `--ignored` link_consumer and real_shelf tests, the memory budget.
  CI's `build.yml` runs the first two on the packaged AppImage.

## 2026-11-15 (cloud session) - step 4

Dead code (D11), on `local/look-step4`: `util::file_url` and `protocol_base` removed (`url_segments_from_path` is now
test-only), the `reload_plugins` command and `api.reloadPlugins`, `rafThrottle` and `nextFrame`, three unused CSS
rules. No unused npm or Cargo dependencies, files or commands were found beyond that.

Tested locally:
- `npm run format:check`, `npm run typecheck`, `npm run build`: pass.
- `python3 scripts/check-version.py`, `check-docs.py`, `check-vendored.py`, `check-design.py`: pass.
- `python3 -m unittest discover -s scripts -p 'test_*.py'`: 12 tests OK.
- `cargo +1.88.0 fmt --all --check`: pass.
- `cargo +1.88.0 clippy --all-targets --locked -- -D warnings`: pass.
- `cargo +1.88.0 clippy --all-targets --locked --target x86_64-pc-windows-gnu -- -D warnings`: pass (needed
  `binutils-mingw-w64-x86-64` for `windres`).
- `python3 scripts/isolate.py cargo +1.88.0 test --manifest-path src-tauri/Cargo.toml --locked`: 88 passed.
- `node scripts/ui-checks/check.mjs` and `behaviour.mjs` (PLAYWRIGHT_CHROMIUM set, run directly, not through Link's
  `e2e.py` runner): PASS.
- Not run here: the `--ignored` link_consumer and real_shelf tests, `tauri build --features e2e`, `check-native.py`.

macOS code compiles only in CI.

## 2026-11-13 (step 3: fixes)

On `claude/tender-feynman-3vt7dg`, each fix with its regression test (Rust unit tests, and
`scripts/ui-checks/behaviour.mjs` against the built UI):

| Finding | Commit | Test |
|---|---|---|
| Step 1 lock (Escape ladder, help dialog, error toast, empty Actions) | 9431109 | `behaviour.mjs` |
| RD-LOOK-1, LK-10, LK-2, LK-1, empty Actions | 4fe14c6 | `behaviour.mjs` (markers removed) |
| LK-7 (CLI) | e12dd17 | `cli::tests::unknown_options_are_reported_and_missing_paths_found` |
| LK-3, LK-11, LK-8 | e06a6d6 | `commands::tests::unreadable_and_broken_links_are_named`, `imaging::tests::avif_decodes`, `commands::tests::warnings_and_errors_are_logged_on_one_line`; behaviour: LK-3 (two), LK-11 (HEIC without a decoder, path-free log line) |
| LK-9 | 8c50d67 | behaviour: `LK-9: Settings shows labelled sections and leaves updates to Tools`; check.mjs settings pages at 800x520 |
| LK-4, LK-5 | d90cbf3 | `text::tests::line_counts`, `archive::tests::zip_times_are_utc`; behaviour: `LK-4` |

Left: L1 (move to Link v1.0.7 once tagged, then leave `LEGACY_PENDING`), untangle (step 2), dead code, the memory
items (U1, W1, OPEN1, W3b, LK1) and budgets, CI targets, Round 5 (notices now include dav1d), release.

## 2026-11-14 (Link v1.0.7, L1)

- Look pins Arcade Link `v1.0.7` (40ec027): Cargo, the design kit (`scripts/sync-design.py`; arcade.css and icons.ts
  changed, the tray icons render identically so their PNGs are kept), and the Link runner clones in ci.yml and
  build.yml. Look already lists `arcade-look` and `app.arcadelook` in `legacy_desktop_ids`, so Link 1.0.7's installer
  retires those entries (L1). Removing `arcade.look` from Link's `LEGACY_PENDING` is a Link change, left to Link's
  owner once a Look build with this pin is on main.
- First CI run on the fixes: clippy `unnecessary_cast` on `tm_gmtoff` (fixed), dav1d 0.9 on the 22.04 AppImage runner
  (now built from source and linked statically, D1), and the native Settings size check (placement now uses the same
  880x600 constant as the window builder).
