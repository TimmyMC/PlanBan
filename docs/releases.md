# Versioning Clabby

Check the label before merging a PR that changes the CLI or engine, including
assets, migrations, Cargo inputs or toolchain. Choose exactly one.

- `semver:patch` for compatible fixes.
- `semver:minor` for compatible features.
- `semver:major` when someone who upgrades must change what they do.

CI fills in a missing label from the title. A bang after the type or scope
wins, then `feat`, then patch. Add the right label before removing a wrong one.

A change breaks compatibility if an existing command or option stops working,
a valid `clabby.toml` changes meaning, stored data becomes unusable, or an agent
must change what it reports through `clabby`. Breaking automatic updates from
an earlier version also counts. Prefer a good compatible design. Make the
break when preserving compatibility would leave technical debt.

The first release is 0.1.0. Each green trunk release uses the highest bump
among program changes since the previous release, resetting lower numbers.
Before 1.0, major means minor. Raise the workspace version floor to 1.0.0
once automatic updates fully work for at least non-major releases. From then
on, breaking automatic updates requires a new major.

Open boards update themselves from these releases, so an old board has to understand a new
release and start it. This part of [`update.rs`](../crates/cli/src/update.rs) is therefore
public: the release files, the signing workflow's path, and what the waiting process and the
board tell each other. A board that can't start is undone. The previous version returns, and
that build is never tried again on that install. The new version has migrated the database by
then, and other boards may still run the previous one, so a migration must leave the database
usable by the previous release.

The release environment must allow deployments only from the branch `trunk`.
Keep release immutability enabled. Each release includes the version, commit
and SHA-256 digests in `release.json`, a shared provenance bundle and a
CycloneDX attestation bundle for each binary. Rerunning the workflow after
publication checks the existing release. Retention keeps ten releases plus
the final release of each major and leaves tags in place.
