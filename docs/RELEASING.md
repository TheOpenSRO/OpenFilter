# Publishing OpenFilter

OpenFilter has its own version in the workspace manifest. The panel, API and command line use that version.

1. Update the workspace version in `Cargo.toml` and refresh the workspace entries in `Cargo.lock`. Add `docs/release_notes/vX.Y.Z.md` and link it in `CHANGELOG.md`. Include the minimum TrueSRO version for new game settings.
2. Run the checks in `AGENTS.md` and `node tools/world_settings_test.cjs`, `node tools/paging_test.cjs`, `node tools/releases_test.cjs` and `node tools/designer_test.cjs`. Use the cross-compilation targets and toolchain in `.github/workflows/ci.yml`.
3. From the tested release commit, run `python3 tools/package_release.py --build` on Linux with Python 3.11 or newer. The script writes six ZIPs and `SHA256SUMS` under `target/dist/vX.Y.Z`. Only the executable, example config, licence and listed documents enter the archives.
4. Run `sha256sum -c SHA256SUMS` in that directory. Test the archives and check `openfilter version` on available platforms. Note which targets were only cross-compiled.
5. Sign the release commit and tag with GPG. Push the commit to dev and the tag to origin. Watch the Release OpenFilter workflow. It checks out the version tag, rebuilds all six packages and publishes a draft after checking all seven uploaded digests. Verify the published downloads against SHA256SUMS.

For a version tagged before automation was installed, push a signed `publish/vX.Y.Z` tag on the workflow commit. The workflow always builds the existing `vX.Y.Z` source tag. Inspect any failed draft before retrying.
