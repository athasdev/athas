# Skills in Athas

## Use a skill locally

Save a self-contained [Agent Skill](https://agentskills.io/specification) at
`.agents/skills/<name>/SKILL.md` in a project or under your home directory. For example,
`.agents/skills/test-plan/SKILL.md` can contain the following Markdown.

```markdown
---
name: test-plan
description: Suggest focused tests for a change.
---
Read the diff. For each changed behavior, give a minimal setup, an action and an expected result.
```

Use **Skills → Filter and sort → Refresh skills** and type `/test-plan` in a session.
The library also refreshes when the window regains focus. Athas attaches the instructions
when selected. It does not install dependencies or run scripts from the skill directory.

The first nonempty body for a slash command wins. Athas checks saved settings, the active
project, home, then enabled extensions. Within each root it reads `.athas/skills`,
`.agents/skills`, `.claude/skills`, and `.codex/skills` in that order. Both
`<name>/SKILL.md` and loose `<name>.md` files are supported up to 256 KiB.
Review instructions before using third-party skills, including skills in a cloned project.

## Maintain the Integrations catalog

Each official entry lives in `extensions/official/skill-<slug>/`. Its `extension.json` supplies
the IDs, version and display metadata. Its `SKILL.md` supplies the instructions. The directory
suffix sets the registry path, so keep it stable. To add a first-party skill, copy
`skill-code-review`, change both IDs and the display metadata, and replace the instructions
and icon. Use one skill per folder. Increment the extension version when updating a skill.

For a public GitHub skill with a sibling `LICENSE.txt`, use the same layout as
`skill-frontend-design`. Set `repository.url` to
`https://github.com/OWNER/REPO/tree/FULL_COMMIT_SHA/PATH` in the manifest.
Fetch and review the two files before including them. Verify redistribution terms, attribution
and whether the instructions depend on other files. The sync command fetches only the Markdown
and license. It never runs downloaded code.

```sh
python3 -B scripts/sync_skills.py --write skill-frontend-design
python3 -B scripts/sync_skills.py
python3 -B scripts/generate_extensions_catalog.py
cargo test -p extensions -p agent_ui --lib
```

The check without `--write` fails on drift. Builds use checked-in files and require no
GitHub connection. Both generators embed the same instructions in the skill contribution.
For an offline staging check, run the following command from the repository root.

```sh
python3 -B scripts/build_extension_registry.py --skills --out .notes/skill-registry
```

For a release, stage against a copy of the current full registry to preserve unrelated
entries. Never replace the production index with the output of an empty skills-only staging
directory. Publish the skill folders before the updated index and manifests through the
website's registry deployment. Generating files here does not publish them.

## Runtime

All Integrations categories use the same [Athas registry](https://athas.dev/extensions/manifests.json)
served from Cloudflare R2. Desktop and web read the last successful snapshot on startup,
refresh immediately and repeat every six hours. A valid response replaces the entire catalog.
A failed refresh preserves the previous snapshot. Without a snapshot, only local installations
are available until the first successful fetch. Removing a listing leaves existing installations intact.

The desktop installer resolves missing skill instructions relative to the registry folder.
A failed download leaves the previous installation intact. GitHub imports run only during
maintenance. The generated `extensions/catalog.json` supplies test fixtures, snapshots and local agent launch metadata.
Development builds with `dev-bridge` also enable `extensions/marketplace-preview`. After loading
a valid Athas registry snapshot they include missing official agents and skills from the generated
catalog. Published entries win by extension ID. The cache stores the original response and release
builds continue to follow the published catalog.

The Integrations page shows the installed version when known. For an agent it otherwise shows
the catalog’s package version, which is the minimum for npm packages that allow newer releases.
A locally detected executable with an unknown version is labeled with the catalog version.
Skills use the same slash command and instruction parser in the preview and in chat.

## Maintaining ACP agents

Use the [ACP registry](https://github.com/agentclientprotocol/registry) for adapter metadata
and icons. The [registry feed](https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json)
lists the npm package, arguments and environment for each npx distribution. Check the exact
package version’s npm `bin` map for the command. The registry ID and executable can differ.
Keep the npm package name unversioned in new manifests and put its version in `install.version`.
Keep native Codex (`codex`) separate from the ACP adapter (`codex-acp`).
Regenerate the catalog and run the same checks as for skills.

To stage the complete registry from official manifests and package metadata, run
`python3 -B scripts/build_extension_registry.py --all --out .notes/registry`.
This regenerates both indexes, including removals. Verify package archives separately before
publishing the indexes.
