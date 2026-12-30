# Extensions catalog

These are the approved extensions for the Start menu. To install one, open **Driftglass settings**,
choose **Extensions**, then **Browse catalog**. What's on the `main` branch here is what
everyone sees, so merging something is approving it.

## Adding yours

1. Make it as described in [Writing extensions](../docs/extensions.md), and use it for a while.
2. Copy its folder here. The name of the folder can have small letters, digits and hyphens.
   Leave out `.catalog`, if it has one.
3. Update the list, which also checks your extension:

   ```powershell
   $env:UPDATE_CATALOG = 1; cargo test catalog; $env:UPDATE_CATALOG = $null
   ```

4. Open a pull request with your folder and `catalog.json`. Say what it does, and why it
   needs any program it runs or site it contacts.

To see it in the app first, point a debug build at your copy of this folder:

```powershell
$env:DRIFTGLASS_CATALOG = "$PWD\extensions"; cargo run -- --panel dock-settings
```

**To change one**, raise its `version` and do the same from step 3. Users then see **Update**.
Updates replace an extension's files and leave anything else in its folder alone.

## What gets approved

- It has a `description`, `version` and `author`, and keywords that no other one here uses.
- Scripts are readable, and do what the description says. Programs (`.exe`) need a very good
  reason, and their source.
- It doesn't download code, collect anything, or ask for administrator rights without saying so.
- What was typed comes from `DRIFTGLASS_QUERY`, and is never run as code.
- At most 20 files of up to 1 MB each, without folders inside.

## Reviewing

Read every file, because installing one turns it on and it can do whatever the user can.
Then run `cargo test`: it fails if the list doesn't match the files. The app checks each
download against the list, and doesn't install anything that's different.
