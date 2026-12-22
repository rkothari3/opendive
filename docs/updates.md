# Updates

Updates are off. This build has no update key and there is no release feed, so
`opendive update check` answers without contacting anything:

```
This build has no update key, so it cannot verify updates. Download new versions from the releases page.
```

## Turning them on

These steps are for the person who publishes OpenDive. Nobody has run them yet.

1. Create the GitHub repository `rkothari3/opendive`, or change `FEED_REPO` in
   `src/opendive/update.py` to the repository you will release from. It has to be
   public, because the updater sends no credentials.
2. Make the key once, outside the repository:

   ```powershell
   .venv\Scripts\python.exe scripts\sign_update.py keygen --key C:\secure\opendive-update.key
   ```

   Back the file up offline. If you lose it, installed copies can never verify
   another update. If it leaks, anyone who can publish a release can sign one.
3. Paste the printed line into the `keys` list in `src/opendive/update_keys.json`,
   commit it, and build the setup .exe from that commit. Only builds that ship the key
   can update.
4. For each release, raise the version, build the setup .exe, then sign it:

   ```powershell
   .venv\Scripts\python.exe scripts\sign_update.py sign --key C:\secure\opendive-update.key --installer path\to\OpenDive-2.0.1-x64-setup.exe
   ```

   Add `--publisher "Your Name"` if the installer is code-signed. Installer names may use only
   letters, digits, `.`, `_` and `-`.
5. Publish the GitHub release `v<version>` (not a draft or prerelease) with the setup .exe,
   `opendive-update.json` and `opendive-update.json.sig`.

## What the updater checks

The manifest's Ed25519 signature, that the version is newer than yours, and the
download's size and SHA-256. It saves into a folder only you can read. It does
not install anything, and it does not check the installer's Authenticode publisher.
In the app, Settings > About checks, downloads and opens the installer. It also
looks once a day, which you can turn off there.
