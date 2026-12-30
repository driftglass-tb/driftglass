# Extensions catalog

[`catalog.json`](catalog.json) lists the approved extensions for the Start menu, and where each
one lives. To install one, open **Driftglass settings**, choose **Extensions**, then
**Browse catalog**. The list on the `main` branch here is what everyone sees, so merging
something is approving it.

Every extension has:

- `repo`: its home on GitHub, as `owner/name`.
- `commit`: the version that was approved, as a full commit id.
- `folder`: where it is in that repository. Leave it empty if that's not in a folder.
- `files`: what gets installed, with a checksum of each file.

The app downloads the files from that commit, and only installs them if all of them match.
Later changes in the repository reach nobody until they're approved here too.

The folders next to this file are extensions that have this repository as their home.

## Adding yours

1. Make it as described in [Writing extensions](../docs/extensions.md), and use it for a while.
2. Put it in a public repository on GitHub, and push it.
3. Add it to `catalog.json`. The `id` can have small letters, digits and hyphens. Only name the
   files that it needs to work:

   ```json
   {
     "id": "my-extension",
     "repo": "you/my-extension",
     "commit": "the full id of the commit",
     "folder": "",
     "files": [{ "name": "extension.json" }, { "name": "results.ps1" }]
   }
   ```

4. Fill in the rest, which also checks your extension:

   ```powershell
   $env:UPDATE_CATALOG = 1; cargo test the_catalog_matches -- --ignored; $env:UPDATE_CATALOG = $null
   ```

5. Open a pull request with `catalog.json`. Say what it does, and why it needs any program it
   runs or site it contacts.

To see it in the app first, point a debug build at your copy of the list:

```powershell
$env:DRIFTGLASS_CATALOG = "$PWD\extensions\catalog.json"; cargo run -- --panel settings
```

**To change one**, raise its `version`, push that, then put the new `commit` in the list and do
the same from step 4. Users then see **Update**. Updates replace an extension's files and leave
anything else in its folder alone.

## What gets approved

- It has a `description`, `version` and `author`, and keywords that no other one here uses.
- Scripts are readable, and do what the description says. Programs (`.exe`) need a very good
  reason, and their source.
- It doesn't download code, collect anything, or ask for administrator rights without saying so.
- What was typed comes from `DRIFTGLASS_QUERY`, and is never run as code.
- At most 20 files of up to 1 MB each, all in the same folder.

## Reviewing

Read every file in the approved commit, because installing one turns it on and it can do
whatever the user can. For an update, compare it with the commit that was approved before. Then
check the list against the repositories:

```powershell
cargo test the_catalog_matches -- --ignored
```
