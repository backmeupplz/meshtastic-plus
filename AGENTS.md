# Releasing Mesh+

Publishing a release `vX.Y.Z` on git.borodutch.com is the whole release, for every store. `.forgejo/workflows/release.yml` (Forgejo Actions) then:

- sends the play-flavor bundle to Google Play production;
- sends the iPhone app (`ios/`) to App Review, released automatically once approved. Its build number is the Android `versionCode`;
- then uploads the Mac app (the same `ios/` target built for Mac Catalyst, in its own step so it never holds up the iPhone app) and, once `appstore/screenshots/en-US/mac/` has screenshots (2880×1800), sends it to App Review as the Mac version of the same App Store app;
- attaches the fdroid-flavor APK as `meshplus.apk` to the release and to the same release on the GitHub mirror, which it creates with the same title and notes (releases don't mirror). meshplus.app downloads it from GitHub through `releases/latest/download/meshplus.apk`;
- signs the Mac app with the Developer ID certificate, has Apple notarize it and attaches it as `meshplus-macos.dmg` to both releases (`ios/release.sh`; the certificate expires 2028-01-02, then make a new one and replace the `DEVID_P12` secrets). The Mac runner needs Apple's [Developer ID G2 intermediate](https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer) in its System keychain (`sudo security add-certificates -k /Library/Keychains/System.keychain DeveloperIDG2CA.cer`, once per Mac): the runner's jobs only search that keychain;
- builds the Windows and Linux app (`desktop/build.sh`) and attaches `meshplus-windows-x86_64.exe`, `meshplus-x86_64.AppImage` (no "linux" in its name, as the AppImage catalog asks) and `meshplus-linux-x86_64.{deb,rpm,tar.gz}` to both releases, where meshplus.app links to them (the home page's Windows and Linux FAQ entry, in every language). The app shows the release's version (`MESHPLUS_VERSION`), so `desktop/Cargo.toml` needs no bump;
- marks the GitHub release as latest once all seven files are on it (`RELEASE_FILES` in the workflow; add new files there), so the site's `releases/latest/download/` links keep serving the previous version until then, or for as long as a job has failed. Running the failed job again completes the set (the iPhone and Mac job stays red, as Apple refuses the same build twice, but still makes the .dmg). When a release goes out without one of the files on purpose (e.g. `STORE_APPSTORE_PAUSED` skips the .dmg), mark it by hand: `gh release edit vX.Y.Z --repo backmeupplz/meshtastic-plus --latest`. That breaks the missing file's link;
- brings the F-Droid merge request (!51979) up to the release while it's open. Once it's merged, F-Droid builds each new `v*` tag itself and ships `meshplus.apk` only if its own build matches it.

A previous version still waiting for review or in review is replaced on both stores.

Before publishing, in one commit on `main`:

1. Bump `versionCode` (+1; it must be higher than any code already on Play, or the Play upload fails) and `versionName` (`X.Y.Z`, matching the tag) in `app/build.gradle.kts`.
2. Add `fastlane/metadata/android/en-US/changelogs/<versionCode>.txt`: one or two plain sentences for users (≤500 chars), with no mention of Android or iPhone. Play, the App Store (What's New) and F-Droid all show it.

Then run `tea release create --repo backmeupplz/meshtastic-plus --tag vX.Y.Z --target main --title "Mesh+ X.Y.Z" --note-file fastlane/metadata/android/en-US/changelogs/<versionCode>.txt` and check the Release workflow run on git.borodutch.com.

To try a release without publishing anything, run the Release workflow by hand (Actions → Release → Run workflow on git.borodutch.com) with mode `dry-run`. It builds both apps and shows what it would do. Mode `testflight-only` uploads the iPhone build to TestFlight without submitting it. If only the desktop job of a release failed, run it with that release's tag and mode `desktop-only`: it builds the Windows and Linux app again and attaches it to both releases, without touching the stores.

`.github/scripts` is shared with ABS+, Todorant, Quilcast and Raincity, so keep it identical in all five repos. The repo-specific values live in the workflow's `env`.

## Store texts

Each language's App Store listing (name, subtitle, keywords, promotional text, description, screenshot captions and the Play feature graphic tagline) is in `appstore/<App Store locale>/listing.md`, with en-US in `appstore/listing.md`. Its Play and F-Droid texts are in `fastlane/metadata/android/<Play code>/`. The App Store texts describe the iPhone app, which has no SMS relay, USB or firmware updates, and never name another platform. `node scripts/store-copy.mjs` checks every language against the stores' limits and keyword rules, and the Store texts workflow runs it on every change. The keyword research behind them is in prime-radiant `projects/meshplus/drafts/aso-<locale>.md`.

## Store screenshots

Every language has its own screenshots, taken from release builds on the demo node and put under that language's captions:

1. `ios/screenshots.sh` (env `DEVICE`, `LANGS`, `OUT`) takes the five App Store shots in each app language: `OUT=<raw dir>/ios` on an iPhone 18 Pro Max simulator (iOS 27.0, 1320×2868), `OUT=<raw dir>/duo` on an iPhone Duo for its cover display, and `OUT=<raw dir>/ipad` on a 13" iPad simulator in portrait (2064×2752), and `DEVICE=mac OUT=<raw dir>/mac` for the Mac app's window (1280×800 pt). The Mac run drives the app on this Mac's own screen, so it only runs in a window Nikita names, starting with `LANGS=en`, while no other session has windows or dialogs up (its clicks land on whatever is on top). It needs Automation Mode without a password (`sudo automationmodetool enable-automationmode-without-authentication`; `disable-...` afterwards), and this Mac's 1x VNC display gives 1280×800 px shots, which compose.py scales up.
2. `python3 scripts/shots/android.py <fdroid release APK> <raw dir>/<phone|tab7|tab10> [language ...]` takes the seven Play shots on an emulator (`ANDROID_SERIAL`, API 34 with a hardware keyboard, plus [ADB Keyboard](https://github.com/senzhk/ADBKeyBoard) in `ADB_KEYBOARD_APK` to type non-ASCII text). It shows the demo's SMS room, where Base Camp's phone relays texts and a missed call; only the fdroid build has the relay (the Listings workflow leaves shots 2-4 out of Play). A 7" or 10" tablet in portrait shows the list next to the open room.
3. `python3 scripts/shots/compose.py <raw dir> [locale ...]` (Google Chrome and the Python `websockets` package) captions them and writes the feature graphics: `appstore/screenshots/<locale>/` (6.9"; Duo cover in `duo-outer/`) and `fastlane/metadata/android/<Play code>/images/` (F-Droid reads these too); 13" iPad frames go to `appstore/screenshots/<locale>/ipad-13/` and Mac ones (2880×1800) to `appstore/screenshots/<locale>/mac/`. A release submits the Mac app as soon as `appstore/screenshots/en-US/mac/` has files, so only real Mac shots go there. It fails if a caption takes more than two lines or any box comes within 24 px of an edge or another box.

The Listings workflow (Actions → Listings, dry-run by default) sends the texts and screenshots to Play, where they go to review, and to the App Store version being prepared; a release sends the App Store ones right before it submits. The Listings workflow only updates the iPhone, iPad and iPhone Duo (`duo-outer/`) listing; the Mac one (`mac/` screenshots) goes up with a release.
