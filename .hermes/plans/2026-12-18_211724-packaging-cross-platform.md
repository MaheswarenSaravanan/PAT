# PAT — Cross-Platform Packaging Plan (Windows / Linux / macOS)

Spec source: repo `initial_specification_doc.md` §7 (single-binary distribution). This plan packages the already-built `pat` binary for all three platforms.

---

## Goal

Publish installable, verified `pat` binaries for Windows x64, Linux x64, and macOS (Apple Silicon only) through a GitHub Actions release pipeline, with per-platform install docs and optional Homebrew/winget distribution.

## Current context / assumptions (verified 2026-12-18)

- Repo: `/Users/mahes/Documents/Projects/PAT`, git remote **exists**: `https://github.com/MaheswarenSaravanan/PAT.git`. HEAD `0df6d29`, tag `v0.1.0` exists (but predates any pipeline — first asset-bearing release should be a new tag, e.g. `v0.1.1`).
- `gh` CLI 2.97.0 installed but **not logged in** (`gh auth status` fails). Task 0.1 fixes this (interactive — you must run it).
- Release binary on macOS: Mach-O arm64, 42 MB. `otool -L` shows **only system frameworks** (CoreML, Foundation, …) — the ONNX runtime used by `fastembed`/`ort` is **statically linked**. Conclusion: each platform ships as **one self-contained binary**; no ONNX dylib bundling needed *on macOS*. The release workflow's per-platform smoke test (Task 2.2) proves the same for Windows/Linux; if a platform ever shows a dynamic ONNX dep, see Risk R1 for the bundling fallback.
- No local packaging tools installed (no cargo-dist/cargo-deb/cargo-rpm) — the plan is **CI-driven**; nothing but git+gh is needed locally.
- Platform-specific code already exists and is CI-testable: daemonization (`process_group(0)` vs Windows `creation_flags`), `server stop` (`kill` vs `taskkill`), config paths (`directories` crate).
- Decisions (confirmed by user, 2026-12-18): license = **MIT**; repo is/will be **public**; **Apple Silicon only** (no Intel-Mac asset); **no Linux ARM64** asset; first release tag **v0.1.1**; no Apple Developer account (Phase 6 skipped).

## Architecture / proposed approach

A GitHub Actions pipeline keyed on `v*` tags: a matrix of **native** builds (one runner per platform OS; no cross-compilation) produces one archive per platform with the binary + README + LICENSE; an Ubuntu job adds `.deb` (cargo-deb) and an experimental `.rpm` (cargo-rpm, non-blocking); a release job collects everything plus a `sha256sums.txt` into a GitHub Release using the built-in `GITHUB_TOKEN` (no local gh needed for publishing). Each matrix job **smoke-tests its own artifact** (`--version` + a full `server start → curl API → server stop` cycle) so "it builds" never passes as "it runs". Optional channels after the first release: a Homebrew tap formula and a winget manifest (exact contents included). Code signing/notarization is skipped (no developer account) with documented Gatekeeper/SmartScreen workarounds.

---

## Phase 0 — Prerequisites

### Task 0.1 — Authenticate gh (you must do this interactively)
- [ ] Run: `gh auth login` → choose GitHub.com → HTTPS → login with web browser (or paste a token).
- Verify: `gh auth status` → expected: `✓ Logged in to github.com account <your-user>`.
- Also check repo visibility: `gh repo view MaheswarenSaravanan/PAT --json visibility,isPrivate` → if `"isPrivate": true`, make it public (Settings → General → Danger Zone → Change visibility) **before** Tasks 5.x (brew/winget require public). Releases/CI work on private repos too, but users can't download.
- No commit (no file changes).

### Task 0.2 — Confirm the ONNX static-link claim on this host (evidence for R1)
- [ ] Commands (read-only):
```bash
otool -L target/release/pat | grep -ci onnx   # expected: 0
ls -lh target/release/pat                     # expected: ~42M
```
- If the first command ever prints >0, stop and read Risk R1 before continuing.

## Phase 1 — Packaging metadata

### Task 1.1 — License + Cargo.toml metadata + version bump
- [ ] Files: `LICENSE` (create), `Cargo.toml` (edit).
- cargo-deb/cargo-rpm/brew/winget all require `description` + `license` metadata. Create `LICENSE` with the MIT text (license confirmed: MIT):
```text
MIT License

Copyright (c) 2026 Maheswaren Saravanan

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
- In `Cargo.toml`, inside `[package]` add (keep existing keys):
```toml
description = "Cross-platform personal activity tracker: CLI + TUI + local web dashboard with semantic search"
license = "MIT"
repository = "https://github.com/MaheswarenSaravanan/PAT"
homepage = "https://github.com/MaheswarenSaravanan/PAT"
readme = "README.md"
keywords = ["cli", "tui", "tracker", "productivity", "sqlite"]
categories = ["command-line-utilities"]
```
- Bump `version = "0.1.0"` → `version = "0.1.1"` (first release carrying assets; `v0.1.0` tag already exists without them).
- Verify:
```bash
cargo metadata --no-deps --format-version 1 | python3 -c "import json,sys; p=json.load(sys.stdin)['packages'][0]; print(p['version'], p['license'], bool(p['description']))"
# expected: 0.1.1 MIT True
```
- Commit: `git add LICENSE Cargo.toml && git commit -m "packaging: license, crate metadata, version 0.1.1"`

### Task 1.2 — Optional: shrink release binaries (LTO + strip)
- [ ] File: `Cargo.toml` — append:
```toml
[profile.release]
lto = "fat"
codegen-units = 1
strip = true
```
- Verify: `cargo build --release 2>&1 | tail -1` then `ls -lh target/release/pat` → expected: smaller than 42 MB (typically ~30–38 MB). Build takes a few minutes (fat LTO).
- Commit: `git add Cargo.toml && git commit -m "packaging: release profile lto+strip"` (skip this task if you prefer fast local builds; CI strips anyway via Task 2.2).

## Phase 2 — CI pipeline

### Task 2.1 — CI workflow (tests on all three OSes)
- [ ] File: `.github/workflows/ci.yml` (create the directory):
```yaml
name: ci

on:
  push:
    branches: [main]
  pull_request:

jobs:
  test:
    strategy:
      fail-fast: false
      matrix:
        os: [ubuntu-latest, windows-latest, macos-latest]
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: clippy
      - uses: Swatinem/rust-cache@v2
      - name: Test
        run: cargo test --all-targets
      - name: Clippy
        run: cargo clippy --all-targets -- -D warnings
```
- Verify: `git add .github && git commit -m "ci: test+clippy matrix (win/linux/macos)" && git push` → then `gh run watch` → expected: 3 jobs green (first run ~5–10 min per OS; fastembed/ort downloads ONNX prebuilds per platform).
- Note: `cargo test` skips the `#[ignore]`d model-download test, so CI needs no HuggingFace access for tests — but the **release smoke test** (2.2) starts the server; the worker only embeds when descriptions exist, and CI's fresh DB has none, so no model download happens there either.

### Task 2.2 — Release workflow (matrix build + smoke + packages + GitHub Release)
- [ ] File: `.github/workflows/release.yml` (create):
```yaml
name: release

on:
  push:
    tags: ["v*"]
  workflow_dispatch:

permissions:
  contents: write

jobs:
  build:
    strategy:
      fail-fast: false
      matrix:
        include:
          - os: windows-latest
            target: x86_64-pc-windows-msvc
            bin: pat.exe
            asset: pat-windows-x64.zip
          - os: ubuntu-latest
            target: x86_64-unknown-linux-gnu
            bin: pat
            asset: pat-linux-x64.tar.gz
          - os: macos-latest
            target: aarch64-apple-darwin
            bin: pat
            asset: pat-macos-arm64.tar.gz
          # Apple Silicon only + no Linux ARM64 — confirmed by user 2026-12-18.
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
      - name: Build
        run: cargo build --release --target ${{ matrix.target }}
      - name: Strip (unix)
        if: runner.os != 'Windows'
        run: strip "target/${{ matrix.target }}/release/${{ matrix.bin }}" || true
      - name: Package (unix)
        if: runner.os != 'Windows'
        run: |
          mkdir dist
          cp "target/${{ matrix.target }}/release/${{ matrix.bin }}" dist/pat
          cp README.md LICENSE dist/
          tar -czf "${{ matrix.asset }}" -C dist pat README.md LICENSE
      - name: Package (windows)
        if: runner.os == 'Windows'
        shell: pwsh
        run: |
          New-Item -ItemType Directory -Force dist | Out-Null
          Copy-Item "target/${{ matrix.target }}/release/pat.exe" dist/pat.exe
          Copy-Item README.md dist/
          Copy-Item LICENSE dist/
          Compress-Archive -Path dist/pat.exe, dist/README.md, dist/LICENSE -DestinationPath "${{ matrix.asset }}"
      - name: Smoke test — version (unix)
        if: runner.os != 'Windows'
        run: "target/${{ matrix.target }}/release/${{ matrix.bin }} --version"
        # expected output: "pat 0.1.1"
      - name: Smoke test — version (windows)
        if: runner.os == 'Windows'
        shell: pwsh
        run: "& \"target/${{ matrix.target }}/release/pat.exe\" --version"
      - name: Smoke test — server cycle (unix)
        if: runner.os != 'Windows'
        run: |
          B=target/${{ matrix.target }}/release/${{ matrix.bin }}
          $B server start --port 3999 --no-browser
          sleep 2
          curl -sf http://127.0.0.1:3999/api/categories
          echo
          $B server stop
        # expected: prints the categories JSON, then "Dashboard stopped."
      - name: Smoke test — server cycle (windows)
        if: runner.os == 'Windows'
        shell: pwsh
        run: |
          $exe = "target/${{ matrix.target }}/release/pat.exe"
          & $exe server start --port 3999 --no-browser
          Start-Sleep -Seconds 2
          (Invoke-WebRequest -UseBasicParsing http://127.0.0.1:3999/api/categories).Content
          & $exe server stop
      - uses: actions/upload-artifact@v4
        with:
          name: ${{ matrix.asset }}
          path: ${{ matrix.asset }}

  linux-packages:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
      - name: Install cargo-deb
        run: cargo install cargo-deb --locked
      - name: Build .deb
        run: cargo deb
      - name: Build .rpm (experimental, non-blocking)
        continue-on-error: true
        run: |
          cargo install cargo-rpm --locked
          cargo rpm build
      - uses: actions/upload-artifact@v4
        with:
          name: linux-packages
          path: |
            target/debian/*.deb
            target/*.rpm

  release:
    needs: [build, linux-packages]
    if: startsWith(github.ref, 'refs/tags/')
    runs-on: ubuntu-latest
    steps:
      - uses: actions/download-artifact@v4
        with:
          path: assets
          merge-multiple: true
      - name: Flatten + checksums
        run: |
          # merge-multiple preserves artifact directory structure (the .deb
          # arrives under assets/debian/), so flatten before checksumming.
          mkdir flat
          find assets -type f -exec mv -t flat {} +
          cd flat
          sha256sum $(find . -maxdepth 1 -type f ! -name sha256sums.txt -printf '%f\n') > sha256sums.txt
          cat sha256sums.txt
      - uses: softprops/action-gh-release@v2
        with:
          tag_name: ${{ github.ref_name }}
          files: flat/*
          generate_release_notes: true
          fail_on_unmatched_files: true
```
- Notes for the implementer:
  - `workflow_dispatch` runs build+packages **without** creating a Release (the `release` job is tag-gated) — use it to dry-run the matrix.
  - The smoke steps are the real per-platform verification: they exercise daemonization, the HTTP server, and the API on Windows (taskkill path), Linux, and macOS.
  - If the Windows smoke's `server stop` misbehaves in CI, check `taskkill` output — do not delete the smoke step; fix the cause.
- Verify (dry run first): `git add .github && git commit -m "ci: release pipeline (matrix build + smoke + deb/rpm + gh release)" && git push` → `gh workflow run release.yml` → `gh run watch` → expected: build matrix 4/4 green incl. smoke steps; artifacts listed in the run summary.
- Then tag the release:
```bash
git tag v0.1.1 && git push origin v0.1.1
gh run watch   # watch the tag-triggered run
```
→ expected: Release `v0.1.1` published with assets:
`pat-windows-x64.zip`, `pat-linux-x64.tar.gz`, `pat-macos-arm64.tar.gz`, `pat_0.1.1_amd64.deb`, (`pat-*.rpm` if cargo-rpm worked), `sha256sums.txt`.
Check: `gh release view v0.1.1` → asset list matches.

### Task 2.3 — Local host re-verification of the published macOS asset
- [ ] Commands:
```bash
cd /tmp && rm -rf pat-check && mkdir pat-check && cd pat-check
gh release download v0.1.1 --repo MaheswarenSaravanan/PAT --pattern "pat-macos-arm64.tar.gz"
tar -xzf pat-macos-arm64.tar.gz
./pat --version                       # expected: pat 0.1.1
otool -L pat | grep -ci onnx          # expected: 0 (self-contained)
./pat server start --port 3998 --no-browser && sleep 1 \
  && curl -sf http://127.0.0.1:3998/api/categories && echo \
  && ./pat server stop                # expected: categories JSON + "Dashboard stopped."
cd / && rm -rf /tmp/pat-check
```

## Phase 3 — Install documentation

### Task 3.1 — README install section
- [ ] File: `README.md` — insert after the "Build & install" section (replace that section's cargo-only text with this):
```markdown
## Install

Prebuilt binaries (no Rust toolchain needed) are on
[GitHub Releases](https://github.com/MaheswarenSaravanan/PAT/releases/latest).

**macOS** (Apple Silicon)
```bash
tar -xzf pat-macos-*.tar.gz
sudo mv pat /usr/local/bin/
xattr -d com.apple.quarantine /usr/local/bin/pat 2>/dev/null || true  # unsigned build
pat --version
```

**Linux** (x86_64)
```bash
sudo dpkg -i pat_*_amd64.deb        # Debian/Ubuntu
sudo rpm -i pat-*.rpm               # Fedora/RHEL/SUSE (if published)
# or any distro:
tar -xzf pat-linux-x64.tar.gz && sudo mv pat /usr/local/bin/
```

**Windows** (x64)
Unzip `pat-windows-x64.zip`, then run `pat.exe` or add its folder to `PATH`.
SmartScreen may warn on first run (unsigned build): *More info → Run anyway*.

**First run:** semantic search downloads a ~80 MB embedding model once
(needs internet); everything else works fully offline.
```
- Commit: `git add README.md && git commit -m "docs: per-platform install instructions"`

## Phase 4 — Convenience installer (optional)

### Task 4.1 — `scripts/install.sh`
- [ ] File: `scripts/install.sh` (create):
```bash
#!/usr/bin/env bash
# Installs the latest PAT release for this machine. Usage: bash <(curl -sL <raw-url>) or run locally.
set -euo pipefail
REPO="MaheswarenSaravanan/PAT"
OS=$(uname -s | tr '[:upper:]' '[:lower:]')
ARCH=$(uname -m)
case "$OS-$ARCH" in
  darwin-arm64)  ASSET="pat-macos-arm64.tar.gz" ;;
  linux-x86_64)  ASSET="pat-linux-x64.tar.gz" ;;
  *) echo "No prebuilt asset for $OS-$ARCH — build from source: cargo build --release" >&2; exit 1 ;;
esac
URL=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" \
  | grep -o "\"browser_download_url\": *\"[^\"]*$ASSET\"" | cut -d'"' -f4)
[ -n "$URL" ] || { echo "Could not find $ASSET in latest release" >&2; exit 1; }
TMP=$(mktemp -d)
curl -fsSL "$URL" | tar -xz -C "$TMP"
DEST="$HOME/.local/bin"
mkdir -p "$DEST"
mv "$TMP/pat" "$DEST/pat"
chmod +x "$DEST/pat"
echo "Installed $DEST/pat"
case ":$PATH:" in *":$DEST:"*) ;; *) echo "Add $DEST to your PATH";; esac
command -x xattr >/dev/null 2>&1 && xattr -d com.apple.quarantine "$DEST/pat" 2>/dev/null || true
"$DEST/pat" --version
```
- Make executable: `chmod +x scripts/install.sh`
- Verify (after a release exists): `bash scripts/install.sh` → expected: `Installed /Users/<you>/.local/bin/pat` + `pat 0.1.1`.
- Commit: `git add scripts && git commit -m "packaging: install.sh (latest-release installer)"`

## Phase 5 — Distribution channels (optional, after first release)

### Task 5.1 — Homebrew tap (covers macOS + Linux)
- [ ] Create repo `homebrew-pat`: `gh repo create MaheswarenSaravanan/homebrew-pat --public`
- [ ] File `Formula/pat.rb` in that repo (fill the two sha256 values from the release's `sha256sums.txt`):
```ruby
class Pat < Formula
  version "0.1.1"
  desc "Cross-platform personal activity tracker: CLI + TUI + local web dashboard"
  homepage "https://github.com/MaheswarenSaravanan/PAT"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/MaheswarenSaravanan/PAT/releases/download/v#{version}/pat-macos-arm64.tar.gz"
      sha256 "FILL_MACOS_ARM64_SHA256"
    else
      odie "PAT publishes Apple Silicon binaries only — build from source on Intel Macs."
    end
  end

  on_linux do
    url "https://github.com/MaheswarenSaravanan/PAT/releases/download/v#{version}/pat-linux-x64.tar.gz"
    sha256 "FILL_LINUX_SHA256"
  end

  def install
    bin.install "pat"
  end

  test do
    assert_match "pat", shell_output("#{bin}/pat --version")
  end
end
```
- Push, then verify locally:
```bash
brew tap MaheswarenSaravanan/pat https://github.com/MaheswarenSaravanan/homebrew-pat
brew install pat
pat --version    # expected: pat 0.1.1
```
- Per future release: bump `version` + the two sha256 values in the formula (one commit).

### Task 5.2 — winget (Windows)
- [ ] Fork `microsoft/winget-pkgs`; add `manifests/m/MaheswarenSaravanan/PAT/0.1.1/MaheswarenSaravanan.PAT.yaml` (sha256 from `sha256sums.txt`):
```yaml
PackageIdentifier: MaheswarenSaravanan.PAT
PackageVersion: 0.1.1
PackageLocale: en-US
Publisher: Maheswaren Saravanan
PackageName: PAT
ShortDescription: Personal activity tracker — CLI, TUI and local web dashboard
License: MIT
LicenseUrl: https://github.com/MaheswarenSaravanan/PAT/blob/main/LICENSE
ReleaseNotesUrl: https://github.com/MaheswarenSaravanan/PAT/releases/latest
ManifestType: singleton
ManifestVersion: 1.6.0
Installers:
  - Architecture: x64
    InstallerType: zip
    InstallerUrl: https://github.com/MaheswarenSaravanan/PAT/releases/download/v0.1.1/pat-windows-x64.zip
    InstallerSha256: FILL_WINDOWS_SHA256
    NestedInstallerType: portable
    NestedInstallerFiles:
      - RelativeFilePath: pat.exe
        PortableCommandAlias: pat
```
- Open the PR; winget CI validates the hash against the real download. On a Windows machine afterwards: `winget install --id MaheswarenSaravanan.PAT` (may take days to merge — that's normal).
- Defer: Scoop bucket, AUR PKGBUILD (add only if users ask).

## Phase 6 — Signing (SKIPPED — user confirmed no Apple Developer account, 2026-12-18)

Do not execute this phase. The macOS Gatekeeper workaround in Task 3.1
(`xattr -d com.apple.quarantine`) is the *shipping* procedure, not a stopgap.
Revisit only if the user obtains a Developer ID certificate later.

### Task 6.1 — (Optional, only if you have an Apple Developer account) macOS notarization
- Without it: Gatekeeper shows "cannot be opened because the developer cannot be verified" → the README's `xattr -d com.apple.quarantine` workaround (Task 3.1) covers it.
- With it ($99/yr): add repo secrets `APPLE_CERTIFICATE` (base64 .p12), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_ID`, `APPLE_TEAM_ID`, and after packaging run:
```bash
codesign --force --options runtime --timestamp \
  --sign "$APPLE_CERTIFICATE_NAME" dist/pat
xcrun notarytool submit dist/pat.zip --keychain-profile ac-password --wait
xcrun stapler staple dist/pat
```
- Windows Authenticode signing similarly deferred (SmartScreen workaround documented). Revisit when there's budget or user friction.

---

## Tests / validation

| What | How | Expected |
|------|-----|----------|
| Code health on 3 OSes | Task 2.1 CI matrix | `cargo test` + clippy green on win/linux/macos |
| Binaries actually run per platform | Release workflow smoke steps (version + server start → API curl → stop) | all matrix jobs green; JSON + "Dashboard stopped." in logs |
| ONNX self-containment | Task 0.2 (macOS `otool`) + smoke tests (win/linux) | no external ONNX dylib; binaries run from a clean dir |
| Release assets | `gh release view v0.1.1` | zip + 2–3 tarballs + deb (+rpm) + sha256sums.txt |
| Published asset integrity | Task 2.3 (download, extract, run, otool) | `pat 0.1.1`, server cycle OK |
| Brew channel | Task 5.1 `brew install pat` | installs + `test do` runs `pat --version` |
| winget channel | Task 5.2 PR validation + `winget install` on Windows | hash validated by winget CI |

TDD note: packaging is CI/YAML work — the "red" phase is the dry-run (`workflow_dispatch`) and the first failing run; fix forward until the matrix is green, then tag. Commit per task.

## Risks, tradeoffs, and open questions

**Risks**
1. **ONNX dynamic linking on some platform** (macOS verified static via `otool -L`). If a Linux/Windows smoke test fails with a missing `onnxruntime`/`libonnxruntime` symbol or load error: diagnose with `ldd pat` (linux) / `dumpbin /dependents pat.exe` (windows, via `vswhere`-provided tools or `objdump -p`), then bundle the dylib shipped by ort into the archive next to the binary and document `LD_LIBRARY_PATH`/PATH — or pin `ort` to a statically-linking configuration. The smoke step exists precisely to catch this before users do.
2. ~~Intel-Mac cross-build failure~~ — moot: Apple-Silicon-only confirmed (2026-12-18); no `x86_64-apple-darwin` matrix entry.
3. **glibc floor**: `ubuntu-latest` builds link against a recent glibc; very old distros (e.g. Ubuntu 20.04, glibc 2.31) may refuse to run the Linux binary. Mitigation if users report it: rebuild the Linux job inside `container: ubuntu:20.04` (GitHub supports container jobs) or add a zigbuild target. Deferred until there's signal (YAGNI).
4. **cargo-rpm uncertainty**: tooling may need extra system packages; the job is `continue-on-error: true` — a missing .rpm never blocks the release (tar.gz covers Fedora users).
5. **Unsigned binaries**: Gatekeeper (macOS) + SmartScreen (Windows) warnings. Documented workarounds in README; real fix = signing (Phase 6, paid).
6. **First-run model download** (~80 MB from HuggingFace): offline/air-gapped users get working tracking but no semantic search until the model is cached. Documented in README.
7. **gh not logged in** blocks repo management tasks (0.1, 5.1) but NOT the pipeline itself — releases use the built-in `GITHUB_TOKEN`.

**Tradeoffs**
- Native CI runners instead of cross-compilation: slower (4 builds) but far more reliable, especially for the ort/ONNX dependency.
- Archives + deb/rpm instead of .msi/.dmg installers: less polish, zero extra toolchain risk; winget/brew cover "installer-like" UX later.
- No crates.io publish: `cargo install` would force users to compile ONNX from source — prebuilt binaries are the better install story (publish deferred).

**Open questions — all answered by the user (2026-12-18):**
1. License: **MIT**.
2. Repo: **public**.
3. macOS: **Apple Silicon only** (no x86_64-apple-darwin asset).
4. Linux ARM64: **not wanted**.
5. Apple Developer account: **none** — Phase 6 skipped; README workaround is the shipping procedure.
6. First release tag: **v0.1.1**.

## Definition of done

- [ ] CI matrix green on push to main (win/linux/macos).
- [ ] Release `v0.1.1` published with: windows zip, linux tar.gz, macos arm64 tar.gz, .deb, sha256sums.txt (+ .rpm if cargo-rpm succeeded).
- [ ] Every asset smoke-tested in CI (version + server cycle) and the macOS asset re-verified locally (Task 2.3).
- [ ] README install section covers all three platforms incl. unsigned-build workarounds and the first-run model note.
- [ ] (Optional) brew tap installs; winget PR submitted.
