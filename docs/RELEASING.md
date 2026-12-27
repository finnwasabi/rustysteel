# Releasing

1. Change `version` in `Cargo.toml`, run `cargo check` so that `Cargo.lock` follows, and give the version a heading with the date in `CHANGELOG.md`. Merge that into `main`.
2. Wait for CI on `main`.
3. Tag that commit and push the tag:

   ```
   git tag -a v0.7.0 -m "RustySteel 0.7.0"
   git push origin v0.7.0
   ```

`release.yml` runs all checks again, compares the tag with the version, builds, signs, attests and publishes. Everybody who has RustySteel gets the update within a day, so a tag is final: a mistake is fixed with the next version, not with a moved tag.

## The key

Updates are signed with a minisign key. The private half is the secret `SIGNING_KEY` of the environment `release`, which only runs for tags that start with `v`, and the maintainer has a copy. The public half is `assets/update.pub` and is built into the program.

A new key reaches people only through a release that is still signed with the old one. If the old one is lost, everybody has to install the next version by hand.
